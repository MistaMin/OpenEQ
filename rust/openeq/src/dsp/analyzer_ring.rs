//! Spectrum handoff (port of Source/Analyzer.h). The audio thread writes a private ring and never
//! waits; when the UI is copying the published ring the display update is dropped until a later push.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

pub const ORDER: u32 = 12;
pub const SIZE: usize = 1 << ORDER;

/// A ring and the slot its next sample goes to.
struct Ring {
    data: Box<[f32; SIZE]>,
    write: usize,
}

impl Ring {
    /// Writes `data` (at most SIZE samples) from slot `at`; the next free slot is the new `write`.
    fn put(&mut self, at: usize, data: &[f32]) {
        let first = data.len().min(SIZE - at);
        self.data[at..at + first].copy_from_slice(&data[..first]);
        self.data[..data.len() - first].copy_from_slice(&data[first..]);
        self.write = (at + data.len()) % SIZE;
    }
}

pub struct AnalyzerRing {
    /// Audio thread only: the samples pushed while the UI held `busy`, the last `lag` of them.
    private: UnsafeCell<(Ring, usize)>,
    /// Guarded by `busy`: the ring as of the last publish. Each publish copies only what is new.
    published: UnsafeCell<Ring>,
    busy: AtomicBool,
    generation: AtomicU32,
}

// SAFETY: `private` is touched only by the single audio-thread writer; `published` only while
// holding `busy`, which the audio side takes with a non-blocking try.
unsafe impl Sync for AnalyzerRing {}
unsafe impl Send for AnalyzerRing {}

impl Default for AnalyzerRing {
    fn default() -> Self {
        let ring = || Ring { data: Box::new([0.0; SIZE]), write: 0 };
        Self { private: UnsafeCell::new((ring(), 0)), published: UnsafeCell::new(ring()), busy: AtomicBool::new(false), generation: AtomicU32::new(0) }
    }
}

impl AnalyzerRing {
    /// Audio thread only (single writer).
    pub fn push_samples(&self, data: &[f32]) {
        if data.is_empty() {
            return;
        }
        // SAFETY: single writer, see the Sync note.
        let (private, lag) = unsafe { &mut *self.private.get() };
        let skip = data.len().saturating_sub(SIZE);
        let (at, data) = ((private.write + skip) % SIZE, &data[skip..]);
        let acquired = self.busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_ok();
        // SAFETY (both blocks below): `busy` is held.
        if acquired && *lag == 0 {
            let published = unsafe { &mut *self.published.get() };
            published.put(at, data);
            private.write = published.write;
        } else {
            private.put(at, data);
            *lag = (*lag + data.len()).min(SIZE);
            if !acquired {
                return;
            }
            // The UI held the ring during the last pushes: publish everything they wrote.
            let published = unsafe { &mut *self.published.get() };
            let from = (private.write + SIZE - *lag) % SIZE;
            let first = (*lag).min(SIZE - from);
            published.data[from..from + first].copy_from_slice(&private.data[from..from + first]);
            published.data[..*lag - first].copy_from_slice(&private.data[..*lag - first]);
            published.write = private.write;
            *lag = 0;
        }
        self.generation.store(self.generation.load(Ordering::Relaxed).wrapping_add(1), Ordering::Release);
        self.busy.store(false, Ordering::Release);
    }

    pub fn generation(&self) -> u32 {
        self.generation.load(Ordering::Acquire)
    }

    /// UI thread: the last SIZE samples published, oldest first. Spins while a push publishes.
    pub fn copy_latest(&self, dest: &mut [f32; SIZE]) {
        while self.busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            std::hint::spin_loop();
        }
        // SAFETY: `busy` is held.
        let published = unsafe { &*self.published.get() };
        let tail = SIZE - published.write;
        dest[..tail].copy_from_slice(&published.data[published.write..]);
        dest[tail..].copy_from_slice(&published.data[..published.write]);
        self.busy.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The last SIZE samples of `all`, zeros first while fewer were pushed.
    fn latest(all: &[f32]) -> Vec<f32> {
        let mut want = vec![0.0f32; SIZE.saturating_sub(all.len())];
        want.extend_from_slice(&all[all.len().saturating_sub(SIZE)..]);
        want
    }

    #[test]
    fn copy_is_the_last_size_samples_after_any_pushes_also_when_the_ui_held_the_ring() {
        let ring = AnalyzerRing::default();
        let (mut all, mut published) = (Vec::new(), Vec::new());
        let mut out = Box::new([0.0f32; SIZE]);
        let sizes = [0usize, 1, 7, 64, 333, 4095, 4096, 4097, 9000, 3, 512, 64, 5000, 64, 1];
        for (k, &n) in sizes.iter().enumerate() {
            // Every third push finds the UI copying: it must show up with the next push instead.
            let held = k % 3 == 1;
            if held {
                ring.busy.store(true, Ordering::Relaxed);
            }
            let data: Vec<f32> = (0..n).map(|i| (all.len() + i) as f32 + 0.5).collect();
            ring.push_samples(&data);
            all.extend_from_slice(&data);
            if held {
                ring.busy.store(false, Ordering::Relaxed);
            } else if n > 0 {
                published.clone_from(&all);
            }
            ring.copy_latest(&mut out);
            assert!(out.iter().zip(&latest(&published)).all(|(a, b)| a.to_bits() == b.to_bits()), "after push {k} of {n}");
        }
    }
}
