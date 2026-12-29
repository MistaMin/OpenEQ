//! Static linear-phase convolution (port of Source/LinearPhaseEngine.{h,cpp}).
//!
//! A worker thread designs an immutable kernel from a copied CurveRequest; the audio thread never
//! designs. Kernels are preallocated, and a kernel swap is a published slot index. A new kernel of the
//! same length runs for one kernel of input while the previous one stays audible, then the outputs
//! crossfade for 512 samples. Requests reach the worker through a Seqlock (RT-7); the window shape and
//! impulse padding travel inside the request, so the audio thread never takes the design lock.

use super::fft::{Cf, Fft};
use super::response_model::{self as rm, FilterType, NormalizedStage, StereoMode, GRAPH_BAND_COUNT, MAX_STAGES};
use openplugin::core::Seqlock;
use super::complex::{c as cx, polar, C as Complex64};
use std::cell::UnsafeCell;
use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

const QUALITY_COUNT: usize = 4;
const MAX_KERNEL_ORDER: u32 = 14;
const MAX_KERNEL: usize = 1 << MAX_KERNEL_ORDER;
const MAX_FFT: usize = MAX_KERNEL * 2;
const PATH_COUNT: usize = 4;
const IDENTITY_SLOTS: usize = QUALITY_COUNT;
/// One published, one the audio thread still holds, one to design in.
const WORKER_SLOTS: usize = 3;
const SLOT_COUNT: usize = IDENTITY_SLOTS + WORKER_SLOTS;
const CROSSFADE_SAMPLES: i32 = 512;
const CHUNK: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Target {
    #[default]
    Linear = 0,
    Analog,
    Mixed,
    AnalogZeroLatency,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct CurveBand {
    pub ty: FilterType,
    pub placement: StereoMode,
    pub pan: f32,
    pub frequency: f32,
    pub gain_db: f32,
    pub q: f32,
    pub slope_db: i32,
    pub phase: f32,
    pub audible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CurveRequest {
    pub sample_rate: f64,
    pub fft_order: i32,
    pub count: usize,
    pub mono: bool,
    pub target: Target,
    pub crossover_hz: f64,
    pub window_shape: i32,
    pub window_parameter: f32,
    pub impulse_padding: i32,
    pub bands: [CurveBand; GRAPH_BAND_COUNT],
}

impl Default for CurveRequest {
    fn default() -> Self {
        Self {
            sample_rate: 44100.0,
            fft_order: 12,
            count: 0,
            mono: false,
            target: Target::Linear,
            crossover_hz: 1000.0,
            window_shape: 0,
            window_parameter: 0.0,
            impulse_padding: 1,
            bands: [CurveBand::default(); GRAPH_BAND_COUNT],
        }
    }
}

fn quality_index_for_order(order: i32) -> usize {
    (order - 11).clamp(0, 3) as usize
}
pub(crate) fn kernel_length_for_order(order: i32) -> usize {
    1 << order.clamp(11, 14)
}

struct Kernel {
    order: i32,
    kernel_length: usize,
    mono: bool,
    valid: bool,
    spectrum: Vec<Cf>,
}

impl Kernel {
    fn new() -> Self {
        Self { order: 12, kernel_length: 2048, mono: false, valid: false, spectrum: vec![Cf::default(); PATH_COUNT * MAX_FFT] }
    }
}

/// The worker's design state; also used by `prepare` on the main thread.
struct Designer {
    windows: [Vec<f32>; QUALITY_COUNT],
    window_shape: i32,
    window_parameter: f32,
    kernel_fft: Vec<Fft>,
    pad_fft: Vec<Fft>,
    time: Vec<Cf>,
    bin_ll: Vec<f64>,
    bin_lr: Vec<f64>,
    bin_rl: Vec<f64>,
    bin_rr: Vec<f64>,
    c_ll: Vec<Complex64>,
    c_lr: Vec<Complex64>,
    c_rl: Vec<Complex64>,
    c_rr: Vec<Complex64>,
}

struct Shared {
    kernels: [UnsafeCell<Kernel>; SLOT_COUNT],
    designer: Mutex<Option<Designer>>,
    request: Seqlock<CurveRequest>,
    request_seq: AtomicU64,
    prepared: AtomicBool,
    exit: AtomicBool,
    expected_order: AtomicI32,
    published_slot: AtomicI32,
    /// The slot the audio thread reads, or read last.
    audio_reading: AtomicI32,
    /// The slot the audio thread fades out of when it takes the next one.
    audio_last: AtomicI32,
    completed: AtomicU64,
    published_target: AtomicI32,
    /// Test hook (examples/golden.rs): while set, the worker leaves requests for later.
    hold: AtomicBool,
    handled: AtomicU64,
}

// SAFETY: a kernel slot is written only by the worker (or by prepare while no audio runs and the
// designer lock is held), and only when it is neither the published slot nor one the audio thread
// holds; the audio thread reads only slots it holds, and identity slots. It takes the published slot
// by naming it in `audio_reading` and then finding it still published (`hold_published`); it leaves
// the slot before only after `audio_last` has moved on. The JUCE build does not keep that last slot:
// a second design in a row could overwrite it before the audio thread had faded out of it.
unsafe impl Sync for Shared {}
unsafe impl Send for Shared {}

pub struct LinearPhaseEngine {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
    audio_fft: Vec<Fft>,
    audio_buf: Vec<Cf>,
    audio_time: Vec<Cf>,
    /// Each channel's chunk zero-padded to the transform length; only `[..padded_len]` is ever non-zero.
    padded: [Vec<Cf>; 2],
    padded_len: [usize; 2],
    /// The forward transforms of `padded`, shared by every path that reads the channel.
    spectra: [Vec<Cf>; 2],
    overlap: [Vec<f32>; PATH_COUNT],
    overlap_retire: [Vec<f32>; PATH_COUNT],
    channel_accum: [Vec<f32>; 2],
    channel_fade: [Vec<f32>; 2],
    fade_kernel: Kernel,
    last_kernel_length: usize,
    last_slot: i32,
    engage_left: i32,
    fade_left: i32,
    last_seq_submitted: u64,
}

impl Default for LinearPhaseEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for LinearPhaseEngine {
    fn drop(&mut self) {
        self.shared.exit.store(true, Ordering::Release);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

impl LinearPhaseEngine {
    pub fn new() -> Self {
        let shared = Arc::new(Shared {
            kernels: std::array::from_fn(|_| UnsafeCell::new(Kernel { spectrum: Vec::new(), ..Kernel::new_empty() })),
            designer: Mutex::new(None),
            request: Seqlock::new(CurveRequest::default()),
            request_seq: AtomicU64::new(0),
            prepared: AtomicBool::new(false),
            exit: AtomicBool::new(false),
            expected_order: AtomicI32::new(12),
            published_slot: AtomicI32::new(0),
            audio_reading: AtomicI32::new(-1),
            audio_last: AtomicI32::new(-1),
            completed: AtomicU64::new(0),
            published_target: AtomicI32::new(0),
            hold: AtomicBool::new(false),
            handled: AtomicU64::new(0),
        });
        let s = shared.clone();
        let worker = std::thread::Builder::new().name("OpenEQ IR Builder".into()).spawn(move || run(s)).ok();
        Self {
            shared,
            worker,
            audio_fft: Vec::new(),
            audio_buf: Vec::new(),
            audio_time: Vec::new(),
            padded: Default::default(),
            padded_len: [0; 2],
            spectra: Default::default(),
            overlap: Default::default(),
            overlap_retire: Default::default(),
            channel_accum: Default::default(),
            channel_fade: Default::default(),
            fade_kernel: Kernel::new_empty(),
            last_kernel_length: 0,
            last_slot: -1,
            engage_left: 0,
            fade_left: 0,
            last_seq_submitted: 0,
        }
    }

    /// Main thread, no audio running. Allocates.
    pub fn prepare(&mut self, _sample_rate: f64) {
        let mut guard = self.shared.designer.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(Designer {
                windows: Default::default(),
                window_shape: 0,
                window_parameter: 0.0,
                kernel_fft: (0..QUALITY_COUNT as u32).map(|q| Fft::new(11 + q)).collect(),
                pad_fft: (0..QUALITY_COUNT as u32).map(|q| Fft::new(12 + q)).collect(),
                time: vec![Cf::default(); MAX_FFT],
                bin_ll: vec![0.0; MAX_KERNEL / 2 + 1],
                bin_lr: vec![0.0; MAX_KERNEL / 2 + 1],
                bin_rl: vec![0.0; MAX_KERNEL / 2 + 1],
                bin_rr: vec![0.0; MAX_KERNEL / 2 + 1],
                c_ll: vec![Complex64::default(); MAX_KERNEL / 2 + 1],
                c_lr: vec![Complex64::default(); MAX_KERNEL / 2 + 1],
                c_rl: vec![Complex64::default(); MAX_KERNEL / 2 + 1],
                c_rr: vec![Complex64::default(); MAX_KERNEL / 2 + 1],
            });
        }
        if self.audio_fft.is_empty() {
            self.audio_fft = (0..QUALITY_COUNT as u32).map(|q| Fft::new(12 + q)).collect();
            self.audio_buf = vec![Cf::default(); MAX_FFT];
            self.audio_time = vec![Cf::default(); MAX_FFT];
            for b in self.padded.iter_mut().chain(self.spectra.iter_mut()) {
                *b = vec![Cf::default(); MAX_FFT];
            }
            self.padded_len = [0; 2];
            for b in self.overlap.iter_mut().chain(self.overlap_retire.iter_mut()) {
                *b = vec![0.0; MAX_KERNEL];
            }
            for b in self.channel_accum.iter_mut().chain(self.channel_fade.iter_mut()) {
                *b = vec![0.0; 4096];
            }
            self.fade_kernel = Kernel::new();
        }
        if let Some(d) = guard.as_mut() {
            for k in &self.shared.kernels {
                // SAFETY: the designer lock is held and no audio runs during prepare.
                let k = unsafe { &mut *k.get() };
                if k.spectrum.len() != PATH_COUNT * MAX_FFT {
                    k.spectrum = vec![Cf::default(); PATH_COUNT * MAX_FFT];
                }
            }
            build_windows(d);
            for q in 0..QUALITY_COUNT {
                // SAFETY: as above.
                let k = unsafe { &mut *self.shared.kernels[q].get() };
                build_identity(d, q, k);
            }
        }
        drop(guard);
        self.reset();
        self.shared.published_slot.store(quality_index_for_order(self.shared.expected_order.load(Ordering::Relaxed)) as i32, Ordering::Release);
        self.shared.prepared.store(true, Ordering::Release);
    }

    pub fn reset(&mut self) {
        for b in self.overlap.iter_mut().chain(self.overlap_retire.iter_mut()) {
            b.fill(0.0);
        }
        self.last_kernel_length = 0;
        self.last_slot = -1;
        self.engage_left = 0;
        self.fade_left = 0;
        self.fade_kernel.valid = false;
    }

    pub fn set_expected_order(&self, order: i32) {
        self.shared.expected_order.store(order.clamp(11, 14), Ordering::Relaxed);
    }

    pub fn latency_samples(&self) -> usize {
        if self.shared.published_target.load(Ordering::Relaxed) == Target::AnalogZeroLatency as i32 {
            return 0;
        }
        kernel_length_for_order(self.shared.expected_order.load(Ordering::Relaxed)) / 2
    }

    pub fn published_target(&self) -> i32 {
        self.shared.published_target.load(Ordering::Relaxed)
    }

    pub fn completed_designs(&self) -> u64 {
        self.shared.completed.load(Ordering::Acquire)
    }

    /// Test hook: hold the worker, so a kernel lands only between the blocks of a deterministic run.
    #[doc(hidden)]
    pub fn hold_designs(&self, hold: bool) {
        self.shared.hold.store(hold, Ordering::Release);
    }

    #[doc(hidden)]
    pub fn designs_held(&self) -> bool {
        self.shared.hold.load(Ordering::Acquire)
    }

    /// Every submitted request has been designed.
    #[doc(hidden)]
    pub fn designs_settled(&self) -> bool {
        self.shared.handled.load(Ordering::Acquire) == self.shared.request_seq.load(Ordering::Acquire)
    }

    /// Audio thread. Never waits, never allocates.
    pub fn try_submit(&mut self, request: &CurveRequest) -> bool {
        if !self.shared.prepared.load(Ordering::Acquire) {
            return false;
        }
        self.shared.request.publish(*request);
        self.last_seq_submitted += 1;
        self.shared.request_seq.store(self.last_seq_submitted, Ordering::Release);
        self.shared.expected_order.store(request.fft_order.clamp(11, 14), Ordering::Relaxed);
        self.shared.published_target.store(request.target as i32, Ordering::Relaxed);
        true
    }

    /// Names the published slot as the one being read, so the worker leaves it alone. Starts again
    /// only when the worker has just published another one, which it does every 2 ms at most.
    fn hold_published(&self) -> i32 {
        let mut slot = self.shared.published_slot.load(Ordering::SeqCst);
        loop {
            self.shared.audio_reading.store(slot, Ordering::SeqCst);
            let now = self.shared.published_slot.load(Ordering::SeqCst);
            if now == slot {
                return slot;
            }
            slot = now;
        }
    }

    fn select_kernel(&self, kernel_length: usize) -> usize {
        let published = self.hold_published();
        if published >= 0 && (published as usize) < SLOT_COUNT {
            // SAFETY: the worker does not write a held slot.
            let k = unsafe { &*self.shared.kernels[published as usize].get() };
            if k.valid && k.kernel_length == kernel_length {
                return published as usize;
            }
        }
        quality_index_for_order(self.shared.expected_order.load(Ordering::Relaxed))
    }

    /// Processes up to two channels in place.
    pub fn process(&mut self, left: &mut [f32], mut right: Option<&mut [f32]>) {
        if !self.shared.prepared.load(Ordering::Acquire) || self.audio_fft.is_empty() {
            return;
        }
        let total = left.len();
        let mut offset = 0;
        while offset < total {
            let count = CHUNK.min(total - offset);
            let kernel_length = kernel_length_for_order(self.shared.expected_order.load(Ordering::Relaxed));
            let slot = self.select_kernel(kernel_length);
            // SAFETY: slot is the published or an identity slot (see Shared).
            let incoming = unsafe { &*self.shared.kernels[slot].get() };
            if slot as i32 != self.last_slot || kernel_length != self.last_kernel_length {
                let same_length = self.last_slot >= 0 && kernel_length == self.last_kernel_length && {
                    // SAFETY: the last slot the audio used, held in `audio_last`.
                    let prev = unsafe { &*self.shared.kernels[self.last_slot as usize].get() };
                    prev.valid && prev.kernel_length == kernel_length
                } && incoming.valid
                    && incoming.kernel_length == kernel_length;
                if same_length {
                    if self.engage_left <= 0 && self.fade_left <= 0 {
                        // SAFETY: as above.
                        let prev = unsafe { &*self.shared.kernels[self.last_slot as usize].get() };
                        self.fade_kernel.order = prev.order;
                        self.fade_kernel.kernel_length = prev.kernel_length;
                        self.fade_kernel.mono = prev.mono;
                        self.fade_kernel.valid = true;
                        self.fade_kernel.spectrum.copy_from_slice(&prev.spectrum);
                        for p in 0..PATH_COUNT {
                            let (src, dst) = (&self.overlap[p], &mut self.overlap_retire[p]);
                            dst.copy_from_slice(src);
                        }
                    }
                    for b in self.overlap.iter_mut() {
                        b.fill(0.0);
                    }
                    self.engage_left = kernel_length as i32;
                    self.fade_left = 0;
                } else {
                    for b in self.overlap.iter_mut() {
                        b.fill(0.0);
                    }
                    self.engage_left = 0;
                    self.fade_left = 0;
                    self.fade_kernel.valid = false;
                }
                self.last_slot = slot as i32;
                self.last_kernel_length = kernel_length;
                self.shared.audio_last.store(slot as i32, Ordering::SeqCst);
            }
            let used = if right.is_some() { 2 } else { 1 };
            let [pad_l, pad_r] = &mut self.padded;
            let [len_l, len_r] = &mut self.padded_len;
            pad_chunk(pad_l, len_l, &left[offset..offset + count]);
            if let Some(r) = right.as_deref() {
                pad_chunk(pad_r, len_r, &r[offset..offset + count]);
            }
            let q = quality_index_for_order(incoming.order);
            transform_inputs(&mut self.audio_fft[q], &self.padded, &mut self.spectra, used);
            render_into(&mut self.audio_fft[q], &self.spectra, &mut self.audio_buf, &mut self.audio_time, incoming, &mut self.overlap, &mut self.channel_accum, count, used);
            let handoff = self.fade_kernel.valid && (self.engage_left > 0 || self.fade_left > 0);
            if handoff {
                // The outgoing kernel has the same length, so it hears the same input spectra.
                let fq = quality_index_for_order(self.fade_kernel.order);
                if fq != q {
                    transform_inputs(&mut self.audio_fft[fq], &self.padded, &mut self.spectra, used);
                }
                render_into(&mut self.audio_fft[fq], &self.spectra, &mut self.audio_buf, &mut self.audio_time, &self.fade_kernel, &mut self.overlap_retire, &mut self.channel_fade, count, used);
            }
            for i in 0..count {
                let (mut newer, mut older) = (1.0f32, 0.0f32);
                if handoff && self.engage_left > 0 {
                    newer = 0.0;
                    older = 1.0;
                    self.engage_left -= 1;
                    if self.engage_left == 0 {
                        self.fade_left = CROSSFADE_SAMPLES;
                    }
                } else if handoff && self.fade_left > 0 {
                    newer = 1.0 - self.fade_left as f32 / CROSSFADE_SAMPLES as f32;
                    older = 1.0 - newer;
                    self.fade_left -= 1;
                    if self.fade_left <= 0 {
                        self.fade_kernel.valid = false;
                    }
                }
                left[offset + i] = newer * self.channel_accum[0][i] + older * self.channel_fade[0][i];
                if let Some(r) = right.as_deref_mut() {
                    r[offset + i] = newer * self.channel_accum[1][i] + older * self.channel_fade[1][i];
                }
            }
            offset += count;
        }
    }
}

impl Kernel {
    fn new_empty() -> Self {
        Self { order: 12, kernel_length: 2048, mono: false, valid: false, spectrum: Vec::new() }
    }
}

/// Writes `src` as the real part of `pad`'s head; clears what the previous chunk left past it.
fn pad_chunk(pad: &mut [Cf], len: &mut usize, src: &[f32]) {
    for (p, &x) in pad.iter_mut().zip(src) {
        *p = Cf::new(x, 0.0);
    }
    if *len > src.len() {
        pad[src.len()..*len].fill(Cf::default());
    }
    *len = src.len();
}

fn transform_inputs(fft: &mut Fft, padded: &[Vec<Cf>; 2], spectra: &mut [Vec<Cf>; 2], used: usize) {
    for (pad, spectrum) in padded.iter().zip(spectra.iter_mut()).take(used) {
        fft.forward_into(pad, spectrum);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_into(fft: &mut Fft, spectra: &[Vec<Cf>; 2], product: &mut [Cf], time: &mut [Cf], source: &Kernel, overlap: &mut [Vec<f32>; PATH_COUNT], dest: &mut [Vec<f32>; 2], count: usize, used: usize) {
    let kl = source.kernel_length;
    let spec = &source.spectrum;
    let [o0, o1, o2, o3] = overlap;
    let [d0, d1] = dest;
    let [x0, x1] = spectra;
    if source.mono || used < 2 {
        convolve_path(x0, d0, count, false, &spec[..], o0, kl, fft, product, time);
        if used > 1 {
            convolve_path(x1, d1, count, false, &spec[..], o1, kl, fft, product, time);
        }
    } else {
        convolve_path(x0, d0, count, false, &spec[0..], o0, kl, fft, product, time);
        convolve_path(x1, d0, count, true, &spec[MAX_FFT..], o1, kl, fft, product, time);
        convolve_path(x0, d1, count, false, &spec[2 * MAX_FFT..], o2, kl, fft, product, time);
        convolve_path(x1, d1, count, true, &spec[3 * MAX_FFT..], o3, kl, fft, product, time);
    }
}

/// Overlap-add of one path: `input` is the forward transform of the zero-padded chunk.
#[allow(clippy::too_many_arguments)]
fn convolve_path(input: &[Cf], output: &mut [f32], n: usize, accumulate: bool, spectrum: &[Cf], overlap: &mut [f32], kl: usize, fft: &mut Fft, product: &mut [Cf], time: &mut [Cf]) {
    let fl = kl * 2;
    for ((p, &x), &h) in product[..fl].iter_mut().zip(&input[..fl]).zip(&spectrum[..fl]) {
        let mut v = x;
        v *= h;
        *p = v;
    }
    fft.inverse_unscaled_into(product, time);
    // Only the first n + kl - 1 outputs are read, so only their real parts are scaled.
    let scale = fft.inverse_scale();
    for i in 0..n {
        let s = time[i].re * scale + overlap[i];
        output[i] = if accumulate { output[i] + s } else { s };
    }
    let tail = kl - 1;
    let kept = tail.saturating_sub(n);
    for i in 0..kept {
        overlap[i] = overlap[i + n] + time[i + n].re * scale;
    }
    for i in kept..tail {
        overlap[i] = 0.0 + time[i + n].re * scale;
    }
}

fn run(shared: Arc<Shared>) {
    let mut handled = 0u64;
    while !shared.exit.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(2));
        let seq = shared.request_seq.load(Ordering::Acquire);
        if seq == handled || !shared.prepared.load(Ordering::Acquire) || shared.hold.load(Ordering::Acquire) {
            continue;
        }
        let request = shared.request.read();
        let mut guard = shared.designer.lock().unwrap_or_else(|e| e.into_inner());
        let Some(d) = guard.as_mut() else { continue };
        let published = shared.published_slot.load(Ordering::SeqCst);
        // In this order: the audio thread sets `audio_last` before it names the next slot.
        let reading = shared.audio_reading.load(Ordering::SeqCst);
        let last = shared.audio_last.load(Ordering::SeqCst);
        let mut slot = None;
        for c in IDENTITY_SLOTS..SLOT_COUNT {
            if ![published, reading, last].contains(&(c as i32)) {
                slot = Some(c);
            }
        }
        let Some(slot) = slot else { continue };
        if request.window_shape != d.window_shape || request.window_parameter != d.window_parameter {
            d.window_shape = request.window_shape.clamp(0, 5);
            d.window_parameter = request.window_parameter.clamp(0.0, 1.0);
            build_windows(d);
        }
        // SAFETY: `slot` is neither published nor held by the audio thread (see Shared).
        let k = unsafe { &mut *shared.kernels[slot].get() };
        design_kernel(d, &request, k);
        shared.published_slot.store(slot as i32, Ordering::SeqCst);
        shared.completed.fetch_add(1, Ordering::Release);
        handled = seq;
        shared.handled.store(seq, Ordering::Release);
    }
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..30 {
        term *= (x * x) / (4.0 * k as f64 * k as f64);
        sum += term;
        if term < 1.0e-15 * sum {
            break;
        }
    }
    sum
}

fn build_windows(d: &mut Designer) {
    for q in 0..QUALITY_COUNT {
        let n = 1usize << (11 + q);
        let w = &mut d.windows[q];
        w.clear();
        w.resize(n, 1.0);
        if d.window_shape == 1 {
            let beta = 1.0 + 13.0 * d.window_parameter.clamp(0.0, 1.0) as f64;
            let half = (n / 2) as f64;
            let denom = bessel_i0(beta);
            for (i, v) in w.iter_mut().enumerate() {
                let x = 2.0 * (i as f64 - half) / n as f64;
                *v = (bessel_i0(beta * (1.0 - x * x).max(0.0).sqrt()) / denom) as f32;
            }
        } else {
            let m = (n - 1) as f32;
            let tau = std::f32::consts::TAU;
            for (i, v) in w.iter_mut().enumerate() {
                let x = i as f32 / m;
                let c1 = (tau * x).cos();
                let c2 = (2.0 * tau * x).cos();
                let c3 = (3.0 * tau * x).cos();
                *v = match d.window_shape {
                    2 => 0.5 - 0.5 * c1,
                    3 => 0.54 - 0.46 * c1,
                    4 => 0.42 - 0.5 * c1 + 0.08 * c2,
                    5 => 1.0,
                    _ => 0.35875 - 0.48829 * c1 + 0.14128 * c2 - 0.01168 * c3,
                };
            }
            let exponent = 1.0 + 3.0 * d.window_parameter.clamp(0.0, 1.0);
            for v in w.iter_mut() {
                *v = v.max(1.0e-12).powf(exponent);
            }
        }
    }
}

fn build_identity(d: &mut Designer, q: usize, k: &mut Kernel) {
    let kl = 1usize << (11 + q);
    let bins = kl / 2 + 1;
    d.bin_ll[..bins].fill(1.0);
    d.bin_lr[..bins].fill(0.0);
    d.bin_rl[..bins].fill(0.0);
    d.bin_rr[..bins].fill(1.0);
    k.order = 11 + q as i32;
    k.kernel_length = kl;
    k.mono = false;
    let lists = [d.bin_ll.clone(), d.bin_lr.clone(), d.bin_rl.clone(), d.bin_rr.clone()];
    for (p, bins) in lists.iter().enumerate() {
        render_real(d, bins, kl, p, k, false, 2);
    }
    k.valid = true;
}

fn mixed_crossover_weight(f: f64, c: f64) -> f64 {
    let oct = (f.max(1.0) / c.max(1.0)).log2();
    let t = oct.clamp(-0.5, 0.5);
    0.5 * (1.0 + (PI * (t + 0.5)).cos())
}

fn stage_response(st: &NormalizedStage, f: f64, sr: f64) -> Complex64 {
    let w = 2.0 * PI * f / sr;
    let z1 = polar(1.0, -w);
    let z2 = z1 * z1;
    let num = (z1 * st.c[1] as f64 + st.c[0] as f64) + z2 * st.c[2] as f64;
    let den = cx(1.0, 0.0) + z1 * st.c[3] as f64 + z2 * st.c[4] as f64;
    num / den
}

fn rotate(response: Complex64, rotation: f64) -> Complex64 {
    let magnitude = response.norm();
    if magnitude < 1.0e-12 { return response; } // a tiny bin's power overflows f32 under a negative phase (NaN at zero)
    response.powf(rotation) * magnitude.max(1.0e-12).powf(1.0 - rotation)
}

#[derive(Clone, Copy, Default)]
struct PreparedBand {
    include: bool,
    placement: StereoMode,
    pan: f32,
    stage_count: usize,
    stages: [NormalizedStage; MAX_STAGES],
}

fn design_kernel(d: &mut Designer, r: &CurveRequest, dest: &mut Kernel) {
    let order = r.fft_order.clamp(11, 14);
    let kl = 1usize << order;
    let bins = kl / 2 + 1;
    dest.order = order;
    dest.kernel_length = kl;
    dest.mono = r.mono;
    dest.valid = false;
    if r.sample_rate <= 0.0 {
        return;
    }
    let causal = r.target == Target::AnalogZeroLatency;
    let design_rate = if r.target == Target::Analog || causal { r.sample_rate * 16.0 } else { r.sample_rate };
    let mut prepared = [PreparedBand::default(); GRAPH_BAND_COUNT];
    let band_count = r.count.min(GRAPH_BAND_COUNT);
    let any_free_phase = r.bands.iter().any(|b| b.audible && (b.phase.abs() > 1.0e-6 || causal));
    let complex_allowed = any_free_phase || (r.target == Target::Mixed && !r.mono);
    for i in 0..band_count {
        let b = &r.bands[i];
        if !b.audible || !rm::supported_in_linear_phase(b.ty) {
            continue;
        }
        let designed = rm::design_band(b.ty, b.frequency, b.gain_db, b.q, b.slope_db, design_rate);
        let p = &mut prepared[i];
        p.include = designed.stage_count > 0;
        p.placement = b.placement;
        p.pan = b.pan;
        p.stage_count = designed.stage_count;
        for s in 0..designed.stage_count {
            p.stages[s] = rm::normalize_biquad(&designed.raw[s]);
        }
    }
    for bin in 0..bins {
        let f = (bin as f64 * r.sample_rate / kl as f64).max(1.0);
        if r.mono && !complex_allowed {
            let mut g = 1.0;
            for p in prepared.iter().filter(|p| p.include) {
                for st in &p.stages[..p.stage_count] {
                    g *= rm::stage_magnitude(st, f, design_rate);
                }
            }
            d.bin_ll[bin] = g;
            d.bin_lr[bin] = 0.0;
            d.bin_rl[bin] = 0.0;
            d.bin_rr[bin] = g;
        } else if r.mono {
            let mut ll = cx(1.0, 0.0);
            for i in 0..band_count {
                let p = &prepared[i];
                if !p.include {
                    continue;
                }
                let mut resp = cx(1.0, 0.0);
                for st in &p.stages[..p.stage_count] {
                    resp *= stage_response(st, f, design_rate);
                }
                if causal || r.bands[i].phase.abs() > 1.0e-6 {
                    let rot = if causal { 1.0 } else { (r.bands[i].phase as f64).clamp(-1.0, 1.0) };
                    resp = rotate(resp, rot);
                }
                ll *= resp;
            }
            d.c_ll[bin] = ll;
        } else {
            let mut m = rm::RealMatrix::default();
            for p in prepared.iter().filter(|p| p.include) {
                let mut g = 1.0;
                for st in &p.stages[..p.stage_count] {
                    g *= rm::stage_magnitude(st, f, design_rate);
                }
                m = rm::multiply(rm::band_matrix(g, p.placement, p.pan), m);
            }
            d.bin_ll[bin] = m.ll;
            d.bin_lr[bin] = m.lr;
            d.bin_rl[bin] = m.rl;
            d.bin_rr[bin] = m.rr;
        }
        if complex_allowed {
            let one = cx(1.0, 0.0);
            let zero = cx(0.0, 0.0);
            let (mut ll, mut lr, mut rl, mut rr) = (one, zero, zero, one);
            for i in 0..band_count {
                let p = &prepared[i];
                if !p.include {
                    continue;
                }
                let phase = if causal { 1.0 } else { r.bands[i].phase };
                let mut resp = one;
                for st in &p.stages[..p.stage_count] {
                    resp *= stage_response(st, f, design_rate);
                }
                if phase.abs() > 1.0e-6 {
                    resp = rotate(resp, (phase as f64).clamp(-1.0, 1.0));
                }
                let rt = rm::band_matrix(1.0, p.placement, p.pan);
                let (bll, blr, brl, brr) = (resp * rt.ll, resp * rt.lr, resp * rt.rl, resp * rt.rr);
                let nll = bll * ll + blr * rl;
                let nlr = bll * lr + blr * rr;
                let nrl = brl * ll + brr * rl;
                let nrr = brl * lr + brr * rr;
                ll = nll;
                lr = nlr;
                rl = nrl;
                rr = nrr;
            }
            let w = if r.target == Target::Mixed { mixed_crossover_weight(f, r.crossover_hz) } else { 1.0 };
            d.c_ll[bin] = ll * w + cx(d.bin_ll[bin], 0.0) * (1.0 - w);
            d.c_lr[bin] = lr * w + cx(d.bin_lr[bin], 0.0) * (1.0 - w);
            d.c_rl[bin] = rl * w + cx(d.bin_rl[bin], 0.0) * (1.0 - w);
            d.c_rr[bin] = rr * w + cx(d.bin_rr[bin], 0.0) * (1.0 - w);
        }
    }
    let padding = r.impulse_padding.clamp(0, 2);
    if complex_allowed && r.mono {
        let ll = std::mem::take(&mut d.c_ll);
        for p in 0..PATH_COUNT {
            render_complex(d, &ll, kl, p, dest, causal, padding);
        }
        d.c_ll = ll;
    } else if complex_allowed {
        let lists = [std::mem::take(&mut d.c_ll), std::mem::take(&mut d.c_lr), std::mem::take(&mut d.c_rl), std::mem::take(&mut d.c_rr)];
        for (p, l) in lists.iter().enumerate() {
            render_complex(d, l, kl, p, dest, causal, padding);
        }
        let [a, b, c, e] = lists;
        d.c_ll = a;
        d.c_lr = b;
        d.c_rl = c;
        d.c_rr = e;
    } else {
        let lists = [std::mem::take(&mut d.bin_ll), std::mem::take(&mut d.bin_lr), std::mem::take(&mut d.bin_rl), std::mem::take(&mut d.bin_rr)];
        for (p, l) in lists.iter().enumerate() {
            render_real(d, l, kl, p, dest, causal, padding);
        }
        let [a, b, c, e] = lists;
        d.bin_ll = a;
        d.bin_lr = b;
        d.bin_rl = c;
        d.bin_rr = e;
    }
    dest.valid = true;
}

fn render_real(d: &mut Designer, bins: &[f64], kl: usize, path: usize, dest: &mut Kernel, causal: bool, padding: i32) {
    d.time[..kl].fill(Cf::default());
    for bin in 0..=kl / 2 {
        let g = if bins[bin].is_finite() { bins[bin] as f32 } else { 0.0 };
        d.time[bin] = Cf::new(g, 0.0);
        if bin > 0 && bin < kl / 2 {
            d.time[kl - bin] = Cf::new(g, 0.0);
        }
    }
    render_time(d, kl, path, dest, causal, padding);
}

fn render_complex(d: &mut Designer, bins: &[Complex64], kl: usize, path: usize, dest: &mut Kernel, causal: bool, padding: i32) {
    d.time[..kl].fill(Cf::default());
    for bin in 0..=kl / 2 {
        let v = bins[bin];
        let re = if v.re.is_finite() { v.re as f32 } else { 0.0 };
        let im = if v.im.is_finite() { v.im as f32 } else { 0.0 };
        d.time[bin] = Cf::new(re, im);
        if bin > 0 && bin < kl / 2 {
            d.time[kl - bin] = Cf::new(re, -im);
        }
    }
    render_time(d, kl, path, dest, causal, padding);
}

fn render_time(d: &mut Designer, kl: usize, path: usize, dest: &mut Kernel, causal: bool, padding: i32) {
    let q = quality_index_for_order(dest.order);
    let fl = kl * 2;
    d.kernel_fft[q].inverse(&mut d.time[..kl]);
    let window = &d.windows[q];
    let centre = window[kl / 2];
    let wscale = if centre.abs() > 1.0e-8 { 1.0 / centre } else { 1.0 };
    // The inverse ran in place; read it out into the upper half before rewriting the lower half.
    let (lo, hi) = d.time.split_at_mut(kl);
    hi[..kl].copy_from_slice(lo);
    for i in 0..kl {
        let source = if causal { i } else { (i + kl / 2) % kl };
        let pre_ring = causal && i >= kl / 2;
        let wi = if causal { (kl / 2 + i).min(kl - 1) } else { i };
        let s = if pre_ring { 0.0 } else { hi[source].re * window[wi] * wscale };
        lo[i] = Cf::new(s, 0.0);
    }
    if !causal && padding < 2 {
        let keep = kl / 2 + if padding == 0 { 0 } else { kl / 4 };
        for (i, v) in lo.iter_mut().enumerate() {
            if i.abs_diff(kl / 2) > keep {
                *v = Cf::default();
            }
        }
    } else if causal && padding < 2 {
        let keep = kl / 2 + if padding == 0 { 0 } else { kl / 4 };
        for v in lo.iter_mut().take(kl / 2).skip(keep) {
            *v = Cf::default();
        }
    }
    hi[..kl].fill(Cf::default());
    d.pad_fft[q].forward(&mut d.time[..fl]);
    let off = path * MAX_FFT;
    dest.spectrum[off..off + fl].copy_from_slice(&d.time[..fl]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(engine: &LinearPhaseEngine) {
        while !engine.designs_settled() {
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    /// Two designs in a row while the audio thread is between blocks: the next block still fades out
    /// of the filter it used last. The second design used to overwrite that one; a block that came
    /// meanwhile dropped to silence. (Seen at the start of VST3 renders.)
    #[test]
    fn two_designs_between_two_blocks_leave_no_gap() {
        let mut engine = LinearPhaseEngine::new();
        engine.prepare(48000.0);
        // Peaks far above the constant test signal, which passes unchanged; many and long, so that a design takes a while.
        let mut request = CurveRequest { sample_rate: 48000.0, fft_order: 14, count: GRAPH_BAND_COUNT, mono: true, ..Default::default() };
        for band in &mut request.bands {
            *band = CurveBand { ty: FilterType::Bell, frequency: 9000.0, gain_db: 1.0, q: 4.0, audible: true, ..Default::default() };
        }
        let level = 0.5f32;
        let run = |engine: &mut LinearPhaseEngine, blocks: usize| {
            let mut lowest = f32::MAX;
            for _ in 0..blocks {
                let mut block = [level; 512];
                engine.process(&mut block, None);
                lowest = block.iter().fold(lowest, |m, v| m.min(*v));
            }
            lowest
        };
        assert!(engine.try_submit(&request));
        settle(&engine);
        for round in 0..32 {
            run(&mut engine, 2 * MAX_KERNEL / 512 + 2);
            engine.try_submit(&request);
            settle(&engine);
            engine.try_submit(&request);
            // The worker looks for work every 2 ms: the block comes before, during or after the design.
            std::thread::sleep(Duration::from_micros(1500 + 250 * round));
            let lowest = run(&mut engine, 2 * MAX_KERNEL / 512 + 2);
            assert!(lowest > 0.99 * level, "round {round}: the constant signal drops to {lowest}");
            settle(&engine);
        }
    }
}
