//! Parameter display names and ids must identify one parameter each, so hosts and
//! automation that look parameters up by name cannot hit a collision.

use openeq::params::{PARAMS, PARAM_COUNT};
use std::collections::HashSet;

#[test]
fn param_names_are_unique_and_non_empty() {
    assert_eq!(PARAM_COUNT, 1354);
    let mut seen = HashSet::new();
    for p in PARAMS.iter() {
        assert!(!p.name.is_empty(), "empty name on {}", p.id);
        assert!(seen.insert(p.name), "duplicate display name {:?} on {}", p.name, p.id);
    }
}

#[test]
fn param_ids_are_unique() {
    let mut seen = HashSet::new();
    for p in PARAMS.iter() {
        assert!(!p.id.is_empty(), "empty id");
        assert!(seen.insert(p.id), "duplicate id {}", p.id);
    }
}
