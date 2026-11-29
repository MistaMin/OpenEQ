//! In-process list of OpenEQ instances (port of Source/InstanceRegistry.h): ids that are never
//! reused, the host track name, the typed name and the display-name rule. Not for the audio thread.

use crate::shared::Shared;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Weak};

#[derive(Clone, Default)]
pub struct Summary {
    pub id: i32,
    pub name: String,
    pub fallback_name: String,
    pub track_name: String,
    pub user_name: String,
    pub track_colour: Option<u32>,
    pub shared: Weak<Shared>,
}

struct Registry {
    entries: Vec<Summary>,
    next_id: i32,
}

static REGISTRY: Mutex<Registry> = Mutex::new(Registry { entries: Vec::new(), next_id: 0 });
static GENERATION: AtomicU32 = AtomicU32::new(0);

fn lock() -> std::sync::MutexGuard<'static, Registry> {
    REGISTRY.lock().unwrap_or_else(|e| e.into_inner())
}

fn bump() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

pub fn generation() -> u32 {
    GENERATION.load(Ordering::Acquire)
}

pub fn next_id() -> i32 {
    let mut r = lock();
    r.next_id += 1;
    r.next_id
}

pub fn add(id: i32, shared: &Arc<Shared>) {
    let mut r = lock();
    r.entries.push(Summary { id, fallback_name: format!("Instance {id}"), shared: Arc::downgrade(shared), ..Default::default() });
    drop(r);
    bump();
}

pub fn remove(id: i32) {
    lock().entries.retain(|e| e.id != id);
    bump();
}

pub fn set_track(id: i32, name: &str, colour: Option<u32>) {
    let mut r = lock();
    let mut changed = false;
    for e in r.entries.iter_mut().filter(|e| e.id == id) {
        if e.track_name != name || e.track_colour != colour {
            e.track_name = name.to_string();
            e.track_colour = colour;
            changed = true;
        }
    }
    drop(r);
    if changed {
        bump();
    }
}

pub fn set_user_name(id: i32, name: &str) {
    let mut r = lock();
    let mut changed = false;
    for e in r.entries.iter_mut().filter(|e| e.id == id) {
        if e.user_name != name {
            e.user_name = name.to_string();
            changed = true;
        }
    }
    drop(r);
    if changed {
        bump();
    }
}

pub fn shared_for(id: i32) -> Option<Arc<Shared>> {
    lock().entries.iter().find(|e| e.id == id).and_then(|e| e.shared.upgrade())
}

fn base_name(e: &Summary) -> String {
    let typed = e.user_name.trim();
    if !typed.is_empty() {
        return typed.to_string();
    }
    let track = e.track_name.trim();
    if track.is_empty() {
        e.fallback_name.clone()
    } else {
        track.to_string()
    }
}

/// The display-name rule: typed name, else track name, else "Instance <id>", with " (2)" and so on
/// for names an earlier entry already uses.
pub fn assign_display_names(list: &mut [Summary]) {
    let mut used: Vec<String> = Vec::new();
    for e in list.iter_mut() {
        let base = base_name(e);
        let mut candidate = base.clone();
        let mut k = 2;
        while used.contains(&candidate) {
            candidate = format!("{base} ({k})");
            k += 1;
        }
        used.push(candidate.clone());
        e.name = candidate;
    }
}

pub fn snapshot() -> Vec<Summary> {
    let mut v = lock().entries.clone();
    assign_display_names(&mut v);
    v
}

pub fn display_name(id: i32) -> String {
    snapshot().into_iter().find(|e| e.id == id).map(|e| e.name).unwrap_or_else(|| "OpenEQ".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_names_get_a_number_in_registration_order() {
        let mut list = vec![
            Summary { id: 1, fallback_name: "Instance 1".into(), track_name: "Vox".into(), ..Default::default() },
            Summary { id: 2, fallback_name: "Instance 2".into(), track_name: "Vox".into(), ..Default::default() },
            Summary { id: 3, fallback_name: "Instance 3".into(), user_name: "Vox".into(), ..Default::default() },
            Summary { id: 4, fallback_name: "Instance 4".into(), ..Default::default() },
        ];
        assign_display_names(&mut list);
        let names: Vec<_> = list.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Vox", "Vox (2)", "Vox (3)", "Instance 4"]);
    }
}
