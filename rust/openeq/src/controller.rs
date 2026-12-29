//! The editing model of the JUCE processor that is not audio: undo and redo by gesture, A/B slots,
//! the band clipboard, the band operations and the typed instance name. UI and state threads only.
//! Operations return the parameter writes they need; the editor sends them to the host.

use crate::params::{band as bk, bp, hp, BAND_STRIDE, NUM_BANDS, NUM_HARMONICS, PARAMS, PARAM_COUNT};

#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub index: usize,
    pub value: f32,
}

#[derive(Clone, Debug)]
struct Change {
    index: usize,
    from: f32,
    to: f32,
}

#[derive(Clone, Debug)]
struct Step {
    changes: Vec<Change>,
}

#[derive(Default)]
pub struct Controller {
    undo: Vec<Step>,
    redo: Vec<Step>,
    gesture: Option<(String, Vec<Change>)>,
    pub ab_slots: [Option<Vec<f32>>; 2],
    pub ab_slot: usize,
    pub clipboard: Option<Vec<f32>>,
    pub user_name: String,
}

const UNDO_LIMIT: usize = 500;

impl Controller {
    pub fn begin_edit(&mut self, name: &str) {
        if self.gesture.is_some() {
            self.end_edit();
        }
        self.gesture = Some((name.to_string(), Vec::new()));
    }

    /// Records a change made inside a gesture (from the value the parameter had before the gesture).
    pub fn record(&mut self, index: usize, from: f32, to: f32) {
        let Some((_, changes)) = self.gesture.as_mut() else {
            if (from - to).abs() > 1.0e-9 {
                self.push(Step { changes: vec![Change { index, from, to }] });
            }
            return;
        };
        if let Some(c) = changes.iter_mut().find(|c| c.index == index) {
            c.to = to;
        } else {
            changes.push(Change { index, from, to });
        }
    }

    pub fn end_edit(&mut self) {
        if let Some((_, changes)) = self.gesture.take() {
            let changes: Vec<Change> = changes.into_iter().filter(|c| (c.from - c.to).abs() > 1.0e-9).collect();
            if !changes.is_empty() {
                self.push(Step { changes });
            }
        }
    }

    pub fn gesture_open(&self) -> bool {
        self.gesture.is_some()
    }

    fn push(&mut self, step: Step) {
        self.undo.push(step);
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The writes that undo the last step (not recorded again).
    pub fn undo(&mut self) -> Option<Vec<Edit>> {
        self.end_edit();
        let step = self.undo.pop()?;
        let edits = step.changes.iter().rev().map(|c| Edit { index: c.index, value: c.from }).collect();
        self.redo.push(step);
        Some(edits)
    }

    pub fn redo(&mut self) -> Option<Vec<Edit>> {
        self.end_edit();
        let step = self.redo.pop()?;
        let edits = step.changes.iter().map(|c| Edit { index: c.index, value: c.to }).collect();
        self.undo.push(step);
        Some(edits)
    }

    /// switchAB: stores the current state in this slot and returns the writes that load the other.
    pub fn switch_ab(&mut self, cur: &[f32]) -> Vec<Edit> {
        self.ab_slots[self.ab_slot] = Some(cur.to_vec());
        self.ab_slot = 1 - self.ab_slot;
        let next = self.ab_slots[self.ab_slot].clone().unwrap_or_else(|| cur.to_vec());
        diff(cur, &next)
    }

    pub fn copy_ab_to_other(&mut self, cur: &[f32]) {
        self.ab_slots[self.ab_slot] = Some(cur.to_vec());
        self.ab_slots[1 - self.ab_slot] = Some(cur.to_vec());
    }

    /// Whether the slot that is not playing has a split band (it keeps the split path in).
    pub fn other_slot_split(&self) -> bool {
        self.ab_slots[1 - self.ab_slot]
            .as_ref()
            .is_some_and(|v| (0..NUM_BANDS).any(|i| v[bp(i, bk::SPLIT_ON)] > 0.5 && v[bp(i, bk::ACTIVE)] > 0.5))
    }
}

/// The writes that turn `cur` into `next`.
pub fn diff(cur: &[f32], next: &[f32]) -> Vec<Edit> {
    (0..PARAM_COUNT.min(cur.len()).min(next.len())).filter(|&i| cur[i].to_bits() != next[i].to_bits()).map(|i| Edit { index: i, value: next[i] }).collect()
}

pub fn is_band_used(cur: &[f32], i: usize) -> bool {
    i < NUM_BANDS && (cur[bp(i, bk::ACTIVE)] > 0.5 || cur[bp(i, bk::SHOWN)] > 0.5)
}

pub fn find_free_band_slot(cur: &[f32]) -> Option<usize> {
    (0..NUM_BANDS).find(|&i| !is_band_used(cur, i))
}

/// A band's parameters: its block, then its harmonic amounts.
fn band_indices(i: usize) -> impl Iterator<Item = usize> {
    (0..BAND_STRIDE).map(move |k| bp(i, k)).chain((0..NUM_HARMONICS).map(move |k| hp(i, k)))
}

pub fn capture_band(cur: &[f32], i: usize) -> Vec<f32> {
    band_indices(i).map(|p| cur[p]).collect()
}

/// A batch of writes applied in order to a working copy, so later operations see earlier ones.
pub struct Batch<'a> {
    pub cur: Vec<f32>,
    pub edits: Vec<Edit>,
    _p: std::marker::PhantomData<&'a ()>,
}

impl Batch<'_> {
    pub fn new(cur: &[f32]) -> Self {
        Self { cur: cur.to_vec(), edits: Vec::new(), _p: std::marker::PhantomData }
    }
    pub fn set(&mut self, index: usize, value: f32) {
        let v = snap(index, value);
        self.cur[index] = v;
        self.edits.push(Edit { index, value: v });
    }
    pub fn apply_band_values(&mut self, i: usize, values: &[f32], invert_gain: bool) {
        if i >= NUM_BANDS || values.len() != BAND_STRIDE + NUM_HARMONICS {
            return;
        }
        for (p, &v) in band_indices(i).zip(values) {
            let v = if invert_gain && p == bp(i, bk::GAIN) { -v } else { v };
            self.set(p, v);
        }
    }
    /// A slot given up: the next band added to it starts without harmonics.
    pub fn clear_harmonics(&mut self, i: usize) {
        for k in 0..NUM_HARMONICS {
            self.set(hp(i, k), 0.0);
        }
    }
}

/// Every default as the parameter stores it.
pub fn default_values() -> Vec<f32> {
    (0..PARAM_COUNT).map(|i| snap(i, PARAMS[i].default)).collect()
}

/// The value as the JUCE parameter stores it: clamped and snapped to its interval.
pub fn snap(index: usize, value: f32) -> f32 {
    let p = &PARAMS[index];
    let mut v = p.clamp(value);
    let step = crate::params::INTERVALS[index];
    if step > 0.0 {
        v = p.min + ((v - p.min) / step).round() * step;
        v = p.clamp(v);
    }
    v
}

pub fn duplicate_band(cur: &[f32], i: usize, invert_gain: bool) -> Option<(usize, Vec<Edit>)> {
    let slot = find_free_band_slot(cur)?;
    if !is_band_used(cur, i) {
        return None;
    }
    let values = capture_band(cur, i);
    let mut b = Batch::new(cur);
    b.apply_band_values(slot, &values, invert_gain);
    b.set(bp(slot, bk::ACTIVE), 1.0);
    b.set(bp(slot, bk::SHOWN), 1.0);
    Some((slot, b.edits))
}

pub fn split_band(cur: &[f32], i: usize) -> Option<(usize, Vec<Edit>)> {
    if !is_band_used(cur, i) {
        return None;
    }
    let opposite = match (cur[bp(i, bk::STEREO)] as i32).clamp(0, 4) {
        3 => 4,
        4 => 3,
        1 => 2,
        2 => 1,
        _ => return None,
    };
    let slot = find_free_band_slot(cur)?;
    let values = capture_band(cur, i);
    let mut b = Batch::new(cur);
    b.apply_band_values(slot, &values, false);
    b.set(bp(slot, bk::STEREO), opposite as f32);
    b.set(bp(slot, bk::ACTIVE), 1.0);
    b.set(bp(slot, bk::SHOWN), 1.0);
    Some((slot, b.edits))
}

pub fn remove_bands(cur: &[f32], indices: &[usize]) -> Vec<Edit> {
    let mut b = Batch::new(cur);
    for &i in indices.iter().filter(|&&i| i < NUM_BANDS) {
        b.set(bp(i, bk::SHOWN), 0.0);
        b.set(bp(i, bk::ACTIVE), 0.0);
        b.set(bp(i, bk::GAIN), 0.0);
        b.clear_harmonics(i);
    }
    b.edits
}

pub fn clear_all_bands(cur: &[f32]) -> Vec<Edit> {
    let mut b = Batch::new(cur);
    for i in 0..NUM_BANDS {
        b.set(bp(i, bk::SHOWN), 0.0);
        b.set(bp(i, bk::ACTIVE), 0.0);
        b.set(bp(i, bk::SOLO), 0.0);
        b.clear_harmonics(i);
    }
    b.edits
}

pub fn swap_bands(cur: &[f32], a: usize, c: usize) -> Vec<Edit> {
    if a == c || a >= NUM_BANDS || c >= NUM_BANDS {
        return Vec::new();
    }
    let va = capture_band(cur, a);
    let vc = capture_band(cur, c);
    let mut b = Batch::new(cur);
    b.apply_band_values(a, &vc, false);
    b.apply_band_values(c, &va, false);
    b.edits
}

pub fn sort_bands(cur: &[f32], by_type: bool) -> Vec<Edit> {
    let mut entries: Vec<(Vec<f32>, i32, f32)> = (0..NUM_BANDS).filter(|&i| is_band_used(cur, i)).map(|i| (capture_band(cur, i), cur[bp(i, bk::TYPE)] as i32, cur[bp(i, bk::FREQ)])).collect();
    entries.sort_by(|x, y| {
        if by_type && x.1 != y.1 {
            return x.1.cmp(&y.1);
        }
        x.2.partial_cmp(&y.2).unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut b = Batch::new(cur);
    for i in 0..NUM_BANDS {
        if let Some(e) = entries.get(i) {
            b.apply_band_values(i, &e.0, false);
            b.set(bp(i, bk::ACTIVE), 1.0);
            b.set(bp(i, bk::SHOWN), 1.0);
        } else {
            b.set(bp(i, bk::ACTIVE), 0.0);
            b.set(bp(i, bk::SHOWN), 0.0);
            b.clear_harmonics(i);
        }
    }
    b.edits
}

pub fn paste_band(cur: &[f32], clipboard: &[f32], i: usize, invert_gain: bool) -> Option<(usize, Vec<Edit>)> {
    let slot = if is_band_used(cur, i) { i } else { find_free_band_slot(cur)? };
    let mut b = Batch::new(cur);
    b.apply_band_values(slot, clipboard, invert_gain);
    b.set(bp(slot, bk::ACTIVE), 1.0);
    b.set(bp(slot, bk::SHOWN), 1.0);
    Some((slot, b.edits))
}

/// ensureCutSlope: a cut or band pass at slope 0 has order 0; give it 12 dB/oct (slope 0.5).
pub fn ensure_cut_slope(cur: &[f32], i: usize) -> Vec<Edit> {
    use crate::dsp::response_model::FilterType;
    if i >= NUM_BANDS {
        return Vec::new();
    }
    let ty = FilterType::from_index(cur[bp(i, bk::TYPE)] as i32);
    let from_zero = matches!(ty, FilterType::LowCut | FilterType::HighCut | FilterType::BandPass);
    if !from_zero || cur[bp(i, bk::SLOPE_N)] > 0.01 {
        return Vec::new();
    }
    vec![Edit { index: bp(i, bk::SLOPE_N), value: 0.5 }]
}

/// loadFactoryPreset: every parameter to its default, then the preset's band.
pub fn factory_preset(cur: &[f32], index: usize) -> Vec<Edit> {
    use crate::dsp::response_model::FilterType;
    let mut b = Batch::new(cur);
    for (i, p) in PARAMS.iter().enumerate() {
        b.set(i, p.default);
    }
    match index {
        1 => {
            b.set(bp(0, bk::TYPE), FilterType::TiltShelf as i32 as f32);
            b.set(bp(0, bk::FREQ), 800.0);
            b.set(bp(0, bk::GAIN), 4.0);
            b.set(bp(0, bk::ACTIVE), 1.0);
            b.set(bp(0, bk::SHOWN), 1.0);
        }
        2 => {
            b.set(bp(0, bk::TYPE), FilterType::Bell as i32 as f32);
            b.set(bp(0, bk::FREQ), 3500.0);
            b.set(bp(0, bk::GAIN), 3.0);
            b.set(bp(0, bk::Q), 0.8);
            b.set(bp(0, bk::ACTIVE), 1.0);
            b.set(bp(0, bk::SHOWN), 1.0);
        }
        _ => {}
    }
    b.edits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::g;

    fn defaults() -> Vec<f32> {
        PARAMS.iter().map(|p| p.default).collect()
    }

    #[test]
    fn undo_restores_a_gesture_and_redo_replays_it() {
        let mut c = Controller::default();
        c.begin_edit("Gain");
        c.record(3, 0.0, 2.0);
        c.record(3, 2.0, 5.0);
        c.end_edit();
        assert_eq!(c.undo().unwrap(), vec![Edit { index: 3, value: 0.0 }]);
        assert_eq!(c.redo().unwrap(), vec![Edit { index: 3, value: 5.0 }]);
    }

    #[test]
    fn duplicate_goes_to_the_first_free_slot_and_split_takes_the_opposite_side() {
        let mut cur = defaults();
        cur[bp(0, bk::STEREO)] = 3.0; // Left
        let (slot, _) = duplicate_band(&cur, 0, true).unwrap();
        assert_eq!(slot, 3); // bands 0..2 are on by default
        let (slot, edits) = split_band(&cur, 0).unwrap();
        assert!(edits.contains(&Edit { index: bp(slot, bk::STEREO), value: 4.0 }));
    }

    #[test]
    fn band_operations_and_ab_carry_the_harmonics() {
        let mut cur = defaults();
        cur[bp(0, bk::STEREO)] = 3.0; // Left, so it can be split
        cur[bp(1, bk::FREQ)] = 30.0; // sorts before band 0
        for k in 0..NUM_HARMONICS {
            cur[hp(0, k)] = 10.0 + k as f32;
        }
        let after = |edits: &[Edit]| {
            let mut v = cur.clone();
            edits.iter().for_each(|e| v[e.index] = e.value);
            v
        };
        let amounts = |v: &[f32], i: usize| [0, 1, 2, 3].map(|k| v[hp(i, k)]);
        let (set, zero) = ([10.0, 11.0, 12.0, 13.0], [0.0; 4]);
        let (slot, edits) = duplicate_band(&cur, 0, false).unwrap();
        assert_eq!(amounts(&after(&edits), slot), set, "duplicate");
        let (slot, edits) = split_band(&cur, 0).unwrap();
        assert_eq!(amounts(&after(&edits), slot), set, "split");
        let (slot, edits) = paste_band(&cur, &capture_band(&cur, 0), 2, true).unwrap();
        assert_eq!(amounts(&after(&edits), slot), set, "paste");
        let swapped = after(&swap_bands(&cur, 0, 5));
        assert_eq!((amounts(&swapped, 0), amounts(&swapped, 5)), (zero, set), "swap");
        let sorted = after(&sort_bands(&cur, false));
        assert_eq!((amounts(&sorted, 0), amounts(&sorted, 1)), (zero, set), "sort");
        assert_eq!(amounts(&after(&remove_bands(&cur, &[0])), 0), zero, "remove");
        assert_eq!(amounts(&after(&clear_all_bands(&cur)), 0), zero, "clear");
        assert_eq!(amounts(&after(&factory_preset(&cur, 1)), 0), zero, "factory preset");

        let mut c = Controller::default();
        c.copy_ab_to_other(&defaults());
        let b = after(&c.switch_ab(&cur));
        assert_eq!(amounts(&b, 0), zero, "B");
        let back = c.switch_ab(&b);
        assert_eq!([0, 1, 2, 3].map(|k| back.iter().find(|e| e.index == hp(0, k)).unwrap().value), set, "A again");
    }

    #[test]
    fn values_snap_to_the_juce_interval() {
        assert!((snap(bp(0, bk::GAIN), 1.234) - 1.23).abs() < 1.0e-5);
        for i in 0..PARAM_COUNT {
            let s = snap(i, PARAMS[i].default);
            assert_eq!(snap(i, s).to_bits(), s.to_bits(), "{}", PARAMS[i].id);
        }
        assert_eq!(snap(g::INPUT_GAIN, 3.6), 4.0);
    }
}
