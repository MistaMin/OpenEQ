//! Spectrum handoff (port of Source/Analyzer.h). The audio thread writes a private ring and never
//! waits; when the UI is copying the published snapshot the display update is dropped.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

pub const ORDER: u32 = 12;
pub const SIZE: usize = 1 << ORDER;

pub struct AnalyzerRing {
    private_ring: UnsafeCell<Box<[f32; SIZE]>>,
    write_index: UnsafeCell<usize>,
    published: UnsafeCell<Box<[f32; SIZE]>>,
    busy: AtomicBool,
    generation: AtomicU32,
}

// SAFETY: private_ring and write_index are touched only by the single audio-thread writer;
// `published` is guarded by `busy`, taken with a non-blocking try on the audio side.
unsafe impl Sync for AnalyzerRing {}
unsafe impl Send for AnalyzerRing {}

impl Default for AnalyzerRing {
    fn default() -> Self {
        Self {
            private_ring: UnsafeCell::new(Box::new([0.0; SIZE])),
            write_index: UnsafeCell::new(0),
            published: UnsafeCell::new(Box::new([0.0; SIZE])),
            busy: AtomicBool::new(false),
            generation: AtomicU32::new(0),
        }
    }
}

impl AnalyzerRing {
    /// Audio thread only (single writer).
    pub fn push_samples(&self, data: &[f32]) {
        if data.is_empty() {
            return;
        }
        // SAFETY: single writer, see the Sync note.
        let ring = unsafe { &mut *self.private_ring.get() };
        let wi = unsafe { &mut *self.write_index.get() };
        let mut data = data;
        if data.len() > SIZE {
            *wi = (*wi + (data.len() - SIZE) % SIZE) % SIZE;
            data = &data[data.len() - SIZE..];
        }
        let n = data.len();
        let first = n.min(SIZE - *wi);
        ring[*wi..*wi + first].copy_from_slice(&data[..first]);
        ring[..n - first].copy_from_slice(&data[first..]);
        *wi = (*wi + n) % SIZE;

        if self.busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            return;
        }
        // SAFETY: `busy` is held.
        let published = unsafe { &mut *self.published.get() };
        let tail = SIZE - *wi;
        published[..tail].copy_from_slice(&ring[*wi..]);
        published[tail..].copy_from_slice(&ring[..*wi]);
        self.generation.fetch_add(1, Ordering::Release);
        self.busy.store(false, Ordering::Release);
    }

    pub fn generation(&self) -> u32 {
        self.generation.load(Ordering::Acquire)
    }

    /// UI thread. Spins while the audio thread publishes (a copy of 16 KB).
    pub fn copy_latest(&self, dest: &mut [f32; SIZE]) {
        while self.busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            std::hint::spin_loop();
        }
        // SAFETY: `busy` is held.
        dest.copy_from_slice(unsafe { &**self.published.get() });
        self.busy.store(false, Ordering::Release);
    }
}
