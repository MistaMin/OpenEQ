//! Session and preset state in the JUCE build's format (Source/ProcessorState.cpp): the parameter
//! tree as XML, `<PARAMETERS schema="3" ...><PARAM id=".." value=".."/>...</PARAMETERS>`, wrapped in
//! the binary header the JUCE build wrote for sessions. Old sessions and .opeq presets load unchanged.

use crate::engine::{slope_index_to_db, slope_norm_for_cut_db};
use crate::params::{band as bk, bp, NUM_BANDS, PARAMS, PARAM_COUNT};
use openplugin::core::foreign_state::xml::{self, Element};

const MAGIC: u32 = 0x2132_4356;

/// What a state carries besides the parameter values.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extras {
    pub ab_slot: usize,
    pub ab_other: Option<Vec<f32>>,
    pub instance_name: Option<String>,
}

fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            '\n' => o.push_str("&#10;"),
            '\r' => o.push_str("&#13;"),
            c => o.push(c),
        }
    }
    o
}

fn fmt_value(v: f32) -> String {
    let s = format!("{}", v as f64);
    if s.contains('.') || s.contains('e') || s.contains("inf") || s.contains("NaN") {
        s
    } else {
        s + ".0"
    }
}

/// The parameter tree as an XML element (no declaration).
pub fn tree_xml(values: &[f32], extras: Option<&Extras>) -> String {
    let mut o = String::with_capacity(64 * PARAM_COUNT);
    o.push_str("<PARAMETERS schema=\"3\"");
    if let Some(e) = extras {
        o.push_str(&format!(" abSlot=\"{}\"", e.ab_slot));
        if let Some(other) = &e.ab_other {
            o.push_str(" abOther=\"");
            o.push_str(&escape(&format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\n{}\n", tree_xml(other, None))));
            o.push('"');
        }
        if let Some(n) = e.instance_name.as_ref().filter(|n| !n.is_empty()) {
            o.push_str(&format!(" instanceName=\"{}\"", escape(n)));
        }
    }
    o.push('>');
    for (i, p) in PARAMS.iter().enumerate() {
        o.push_str(&format!("<PARAM id=\"{}\" value=\"{}\"/>", p.id, fmt_value(values[i])));
    }
    o.push_str("</PARAMETERS>");
    o
}

/// A session state: the binary header, the XML and a terminating zero.
pub fn save(values: &[f32], extras: &Extras) -> Vec<u8> {
    let text = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?> {}", tree_xml(values, Some(extras)));
    let mut out = Vec::with_capacity(text.len() + 9);
    out.extend_from_slice(&MAGIC.to_le_bytes());
    out.extend_from_slice(&((text.len() + 1) as u32).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
    out.push(0);
    out
}

/// A preset file: the plain XML document.
pub fn preset_file(values: &[f32]) -> String {
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\n{}\n", tree_xml(values, None))
}

/// The XML inside a session state, or the bytes themselves when they are a plain document.
fn xml_bytes(data: &[u8]) -> Option<&[u8]> {
    if data.len() >= 8 && u32::from_le_bytes([data[0], data[1], data[2], data[3]]) == MAGIC {
        let len = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
        let body = data.get(8..)?;
        let body = &body[..len.min(body.len())];
        let end = body.iter().position(|&b| b == 0).unwrap_or(body.len());
        return Some(&body[..end]);
    }
    let start = data.iter().position(|b| !b.is_ascii_whitespace())?;
    (data[start] == b'<').then_some(data)
}

pub fn parse_tree(data: &[u8]) -> Option<Element> {
    let root = xml::parse(xml_bytes(data)?).ok()?;
    (root.name == "PARAMETERS").then_some(root)
}

/// Applies a tree to `values` the way the JUCE build's replaceState did (a parameter the tree does not
/// name takes its default), then runs its migrations. Returns the extras, or None when the bytes are
/// not an OpenEQ state, in which case nothing changed.
pub fn load(data: &[u8], values: &mut [f32]) -> Option<Extras> {
    let root = parse_tree(data)?;
    let mut next = crate::controller::default_values();
    let mut named = vec![false; PARAM_COUNT];
    for child in root.elements() {
        let id = child.attr("id").unwrap_or(&child.name);
        let Some(index) = PARAMS.iter().position(|p| p.id == id) else { continue };
        if let Some(v) = child.attr("value").and_then(|t| t.trim().parse::<f64>().ok()).filter(|v| v.is_finite()) {
            next[index] = crate::controller::snap(index, v as f32);
            named[index] = true;
        }
    }
    let schema: i32 = root.attr("schema").and_then(|s| s.trim().parse().ok()).unwrap_or(1);
    let has_panels = (0..NUM_BANDS).any(|i| named[bp(i, bk::DYN_BELOW_ON)] || named[bp(i, bk::DYN_ABOVE_ON)]);
    if schema < 2 {
        migrate_shown(&mut next);
    }
    if !has_panels {
        migrate_legacy_dynamics(&mut next);
    }
    if schema < 3 {
        migrate_legacy_slopes(&mut next);
    }
    let ab_slot = root.attr("abSlot").and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or(0).clamp(0, 1) as usize;
    let ab_other = root.attr("abOther").filter(|t| !t.is_empty()).and_then(|t| {
        let mut other = crate::controller::default_values();
        load(t.as_bytes(), &mut other).map(|_| other)
    });
    let instance_name = root.attr("instanceName").map(|s| s.trim().chars().take(64).collect());
    values[..PARAM_COUNT].copy_from_slice(&next);
    Some(Extras { ab_slot, ab_other, instance_name })
}

fn migrate_shown(v: &mut [f32]) {
    for i in 0..NUM_BANDS {
        let default_freq = (60.0f32 * 1.75f32.powi(i as i32)).clamp(20.0, 20000.0);
        let p = |k| v[bp(i, k)];
        let non_default = p(bk::ACTIVE) > 0.5
            || (p(bk::FREQ) - default_freq).abs() > 0.5
            || p(bk::GAIN).abs() > 0.01
            || p(bk::TYPE) as i32 != 0
            || (p(bk::Q) - 1.0).abs() > 0.001
            || p(bk::SLOPE) as i32 != 1
            || p(bk::STEREO) as i32 != 0
            || p(bk::SOLO) > 0.5
            || p(bk::DYN_ON) > 0.5;
        if non_default {
            v[bp(i, bk::SHOWN)] = 1.0;
        }
    }
}

fn migrate_legacy_slopes(v: &mut [f32]) {
    use crate::dsp::response_model::FilterType;
    for i in 0..NUM_BANDS {
        let ty = FilterType::from_index(v[bp(i, bk::TYPE)] as i32);
        let value = if matches!(ty, FilterType::LowCut | FilterType::HighCut) { slope_norm_for_cut_db(slope_index_to_db(v[bp(i, bk::SLOPE)] as i32) as f32) } else { 0.0 };
        v[bp(i, bk::SLOPE_N)] = crate::controller::snap(bp(i, bk::SLOPE_N), value);
    }
}

fn migrate_legacy_dynamics(v: &mut [f32]) {
    for i in 0..NUM_BANDS {
        let dynamic = v[bp(i, bk::DYN_ON)] > 0.5;
        let has_panel = v[bp(i, bk::DYN_BELOW_ON)] > 0.5 || v[bp(i, bk::DYN_ABOVE_ON)] > 0.5;
        if !dynamic || has_panel {
            continue;
        }
        let range = v[bp(i, bk::DYN_RANGE)];
        let above = v[bp(i, bk::DYN_ACT)] as i32 == 0;
        let (on, rng, ratio) = if above { (bk::DYN_ABOVE_ON, bk::DYN_ABOVE_RANGE, bk::DYN_ABOVE_RATIO) } else { (bk::DYN_BELOW_ON, bk::DYN_BELOW_RANGE, bk::DYN_BELOW_RATIO) };
        v[bp(i, on)] = 1.0;
        v[bp(i, rng)] = crate::controller::snap(bp(i, rng), range);
        v[bp(i, ratio)] = 100.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_round_trips_bit_for_bit_with_its_extras() {
        let mut v = crate::controller::default_values();
        v[bp(4, bk::GAIN)] = -3.25;
        v[bp(4, bk::ACTIVE)] = 1.0;
        let other = v.clone();
        let extras = Extras { ab_slot: 1, ab_other: Some(other.clone()), instance_name: Some("Kick <in>".into()) };
        let bytes = save(&v, &extras);
        let mut back = vec![0.0; PARAM_COUNT];
        let e = load(&bytes, &mut back).unwrap();
        assert_eq!(back, v);
        assert_eq!(e, extras);
    }

    #[test]
    fn foreign_bytes_change_nothing() {
        let mut v = vec![7.0; PARAM_COUNT];
        assert!(load(b"not a state", &mut v).is_none());
        assert!(load(b"<OTHER/>", &mut v).is_none());
        assert!(v.iter().all(|&x| x == 7.0));
    }

    #[test]
    fn a_session_without_panels_moves_its_dynamics_into_the_matching_panel() {
        let doc = br#"<PARAMETERS schema="3"><PARAM id="b0_dynOn" value="1"/><PARAM id="b0_dynAct" value="1"/><PARAM id="b0_dynRange" value="-9"/></PARAMETERS>"#;
        let mut v = vec![0.0; PARAM_COUNT];
        load(doc, &mut v).unwrap();
        assert_eq!(v[bp(0, bk::DYN_BELOW_ON)], 1.0);
        assert_eq!(v[bp(0, bk::DYN_BELOW_RANGE)], -9.0);
        assert_eq!(v[bp(0, bk::DYN_BELOW_RATIO)], 100.0);
    }
}
