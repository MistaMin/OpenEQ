//! Normalized JSON preset import (port of Source/PresetImport.h and Source/PresetRules.h). Values are
//! 0..1 and keys name band or global parameters; the result is one batch of parameter writes plus
//! notes about what was approximated or left out.

use crate::controller::{Batch, Edit};
use crate::engine::slope_index_to_db;
use crate::params::{band as bk, bp, g, FILTER_TYPES, NUM_BANDS};
use crate::preset_tables as t;

pub struct Result {
    pub bands_imported: usize,
    pub notes: Vec<String>,
    pub edits: Vec<Edit>,
}

#[derive(Clone, Copy, PartialEq)]
enum QMode {
    Direct,
    PowerLaw,
    Fixed,
    TiltSlope,
}

struct Rule(&'static str, QMode, f64, f64, f64);

#[rustfmt::skip]
static RULES: [Rule; 47] = [
    Rule("Low Pass", QMode::Direct, 0.0, 0.0, 0.05), Rule("High Pass", QMode::Direct, 0.0, 0.0, 0.02),
    Rule("Band Pass", QMode::Direct, 0.0, 0.0, 0.3), Rule("Bell", QMode::Direct, 1.0, 1.0, 0.01),
    Rule("Low Shelf", QMode::Direct, 0.0, 0.0, 0.01), Rule("High Shelf", QMode::Direct, 0.0, 0.0, 0.05),
    Rule("Notch", QMode::Direct, 0.0, 0.0, 0.1), Rule("Tilt Shelf", QMode::TiltSlope, 0.0, 0.0, 0.21),
    Rule("Flat Tilt", QMode::Fixed, 0.15, 0.0, 0.10), Rule("Flat Top", QMode::Fixed, 1.1, 0.0, 0.3),
    Rule("Sword", QMode::PowerLaw, 3.63, 0.51, 0.18), Rule("E HP", QMode::Fixed, 0.74, 0.0, 0.02),
    Rule("E LS", QMode::Fixed, 0.621, 0.0, 0.30), Rule("E Low Bell", QMode::Fixed, 0.3, 0.0, 0.12),
    Rule("E LMF", QMode::PowerLaw, 0.396, 0.18, 0.14), Rule("E HMF", QMode::PowerLaw, 0.339, 0.17, 0.05),
    Rule("E High Bell", QMode::Fixed, 0.2, 0.0, 0.12), Rule("E HS", QMode::Fixed, 0.2, 0.0, 0.12),
    Rule("E LP", QMode::Fixed, 0.0, 0.0, 0.04), Rule("G HP", QMode::Fixed, 0.0, 0.0, 0.01),
    Rule("G LS", QMode::Fixed, 0.0, 0.0, 0.09), Rule("G LMF", QMode::Fixed, 0.35, 0.0, 0.15),
    Rule("G LMF", QMode::Fixed, 0.35, 0.0, 0.2), Rule("G HS", QMode::Fixed, 0.0, 0.0, 0.09),
    Rule("G LP", QMode::Fixed, 0.0, 0.0, 0.04), Rule("BritN HP", QMode::Fixed, 0.0, 0.0, 0.01),
    Rule("BritN LS", QMode::Fixed, 0.6, 0.0, 0.24), Rule("BritN Bell", QMode::PowerLaw, 0.5225, 0.165, 0.12),
    Rule("BritN HS", QMode::Fixed, 0.6, 0.0, 0.27), Rule("250 LS", QMode::Fixed, 0.2, 0.0, 0.12),
    Rule("250 Bell", QMode::PowerLaw, 0.863, 0.196, 0.02), Rule("250 HS", QMode::Fixed, 0.2, 0.0, 0.04),
    Rule("VT HP", QMode::Fixed, 0.7, 0.0, 0.02), Rule("VT LP", QMode::Fixed, 0.0, 0.0, 0.01),
    Rule("VT LS", QMode::Direct, 0.0, 0.0, 0.31), Rule("VT Boost", QMode::Fixed, 0.666, 0.0, 0.47),
    Rule("VT Atten", QMode::Direct, 0.0, 0.0, 0.21), Rule("VT LMF", QMode::Fixed, 0.7916, 0.0, 0.02),
    Rule("VT HMF", QMode::Fixed, 0.9412, 0.0, 0.01), Rule("Tone Low", QMode::Direct, 0.0, 0.0, 0.21),
    Rule("Tone High", QMode::Direct, 0.0, 0.0, 0.14), Rule("Brickwall LP", QMode::Direct, 0.0, 0.0, 0.3),
    Rule("Brickwall HP", QMode::Direct, 0.0, 0.0, 0.3), Rule("Allpass L", QMode::Direct, 0.0, 0.0, 0.0),
    Rule("Allpass H", QMode::Direct, 0.0, 0.0, 0.0), Rule("Blue Low", QMode::Direct, 0.0, 0.0, 0.05),
    Rule("Blue High", QMode::Fixed, 0.0, 0.0, 0.05),
];

static SLOT_LABELS: [&str; 47] = [
    "Low Pass", "High Pass", "Band Pass", "Bell", "Low Shelf", "High Shelf", "Notch", "Tilt Shelf", "Flat Tilt", "Flat Top", "Sword", "E HP", "E LS", "E Low Bell", "E LMF", "E HMF",
    "E High Bell", "E HS", "E LP", "G HP", "G LS", "G LMF", "G HMF", "G HS", "G LP", "BritN HP", "BritN LS", "BritN Bell", "BritN HS", "250 LS", "250 Bell", "250 HS", "VT HP",
    "VT LP", "VT LS", "VT Boost", "VT Atten", "VT LMF", "VT HMF", "Tone Low", "Tone High", "Wall LP", "Wall HP", "Allpass L", "Allpass H", "Blue Low", "Blue High",
];

fn shelf_q(slope: f64) -> f64 {
    const QS: [f64; 9] = [0.4875, 0.6431, 0.7780, 0.8338, 0.8782, 0.9576, 0.9914, 1.0263, 1.0263];
    let pos = slope.clamp(0.0, 1.0) * 8.0;
    let i = (pos as usize).min(7);
    QS[i] + (QS[i + 1] - QS[i]) * (pos - i as f64)
}

fn frequency_from_normalised(v: f64) -> f64 {
    10.0 * 3000f64.powf(v.clamp(0.0, 1.0))
}
fn q_from_normalised(v: f64) -> f64 {
    40f64.powf(2.0 * v.clamp(0.0, 1.0) - 1.0)
}
fn stereo_for_step(step: i64) -> f32 {
    [0.0, 5.0, 3.0, 4.0, 1.0, 2.0][step.clamp(0, 5) as usize]
}
fn slope_choice(db: f64) -> f32 {
    let mut best = 0;
    for i in 1..7 {
        if (slope_index_to_db(i) as f64 - db).abs() < (slope_index_to_db(best) as f64 - db).abs() {
            best = i;
        }
    }
    best as f32
}
fn lookup201(table: &[f32; 201], v: f64) -> f64 {
    table[(v.clamp(0.0, 1.0) * 200.0).round() as usize] as f64
}

/// Imports a preset's JSON text against the current values.
pub fn import(json: &str, cur: &[f32]) -> Result {
    let mut r = Result { bands_imported: 0, notes: Vec::new(), edits: Vec::new() };
    let Ok(serde_json::Value::Object(obj)) = serde_json::from_str::<serde_json::Value>(json) else {
        r.notes.push("The file is not a valid .json preset JSON.".into());
        return r;
    };
    let value = |key: &str, fallback: f64| -> f64 {
        match obj.get(key) {
            None | Some(serde_json::Value::Null) => fallback,
            Some(serde_json::Value::Bool(b)) => f64::from(u8::from(*b)),
            Some(serde_json::Value::Number(n)) => n.as_f64().unwrap_or(fallback),
            Some(serde_json::Value::String(s)) => s.trim().parse().unwrap_or(0.0),
            Some(_) => 0.0,
        }
    };
    let has = |key: &str| obj.get(key).is_some_and(|v| !v.is_null());
    let on = |b: bool| if b { 1.0 } else { 0.0 };
    let mut b = Batch::new(cur);
    b.set(g::BYPASS, on(value("Bypass", 0.0) > 0.5));
    b.set(g::POLARITY, on(value("Invert Phase", 0.0) > 0.5));
    let master = lookup201(&t::MASTER_DB, value("Master Vol.", 0.5));
    b.set(g::OUTPUT_GAIN, master.clamp(-24.0, 24.0) as f32);
    if master > 24.0 {
        r.notes.push("Master volume above +24 dB is limited to +24 dB.".into());
    }
    b.set(g::GAIN_SCALE, (-200.0 + 400.0 * value("Gain Scale", 0.75).clamp(0.0, 1.0)) as f32);
    b.set(g::AUTO_GAIN, on(value("Enable Auto Gain", 0.0) > 0.5));
    b.set(g::OUTPUT_PAN, (200.0 * value("Pan", 0.5).clamp(0.0, 1.0) - 100.0) as f32);
    b.set(g::STEREO_WIDTH, (200.0 * value("Width", 0.5).clamp(0.0, 1.0)) as f32);
    b.set(g::SIDE_GAIN, lookup201(&t::SIDE_DB, value("Side Vol.", 1.0)).clamp(-100.0, 12.0) as f32);
    b.set(g::LOOKAHEAD_ON, on(value("Enable Lookahead", 0.0) > 0.5));
    b.set(g::LOOKAHEAD_MS, (20.0 * value("Lookahead", 0.0).clamp(0.0, 1.0)) as f32);
    b.set(g::ULTRA_PRECISION, on(value("Enable DoubleDouble", 0.0) > 0.5));
    if has("Phase Mode") {
        if value("Phase Mode", 0.0) < 0.5 {
            b.set(g::PROCESSING_MODE, 0.0);
        } else {
            r.notes.push("Phase mode other than Minimum Phase is not imported, because its value is not known.".into());
        }
    }
    for key in ["Mix Phase Crossover Freq.", "Linear Phase Precision", "Upsample Factor"] {
        if has(key) {
            r.notes.push(format!("{key} is not imported: the value does not map to an OpenEQ setting yet."));
        }
    }
    b.clear_harmonics(NUM_BANDS); // the main output's; the file has none
    for band in 0..NUM_BANDS {
        let pre = format!("Band{} ", band + 1);
        let v = |k: &str, f: f64| value(&format!("{pre}{k}"), f);
        b.clear_harmonics(band); // the file has none
        if v("Used", 0.0) <= 0.5 {
            b.set(bp(band, bk::SHOWN), 0.0);
            b.set(bp(band, bk::ACTIVE), 0.0);
            continue;
        }
        let slot = (v("Type", 0.0).clamp(0.0, 1.0) * 71.0).round() as usize;
        let slope = v("Slope", 0.5).clamp(0.0, 1.0);
        let source_q = q_from_normalised(v("Q", 0.5)).clamp(0.025, 40.0);
        let gain_db = -30.0 + 60.0 * v("Gain", 0.5).clamp(0.0, 1.0);
        let rule = &RULES[slot.min(RULES.len() - 1)];
        let q = match rule.1 {
            QMode::Direct => source_q,
            QMode::PowerLaw => rule.2 * source_q.powf(rule.3),
            QMode::Fixed => rule.2,
            QMode::TiltSlope => shelf_q(slope) * (0.974 - 0.029 * (gain_db.abs() - 6.0)),
        }
        .clamp(0.025, 40.0);
        if rule.4 > 0.5 {
            let label = SLOT_LABELS.get(slot).copied().unwrap_or("Reserved");
            r.notes.push(format!("Band {}: {label} is approximated by {} (measured error up to {:.1} dB).", band + 1, rule.0, rule.4));
        }
        let Some(type_index) = FILTER_TYPES.iter().position(|n| *n == rule.0) else { continue };
        let freq = frequency_from_normalised(v("Freq.", 0.5));
        if freq > 20000.0 {
            r.notes.push(format!("Band {}: frequency above 20 kHz is limited to 20 kHz.", band + 1));
        }
        b.set(bp(band, bk::TYPE), type_index as f32);
        b.set(bp(band, bk::SHOWN), 1.0);
        b.set(bp(band, bk::ACTIVE), on(v("Enabled", 1.0) > 0.5));
        b.set(bp(band, bk::FREQ), freq.clamp(20.0, 20000.0) as f32);
        b.set(bp(band, bk::GAIN), gain_db as f32);
        b.set(bp(band, bk::Q), q as f32);
        b.set(bp(band, bk::SLOPE), slope_choice(lookup201(&t::SLOPE_DB_PER_OCT, slope)));
        b.set(bp(band, bk::SLOPE_N), slope as f32);
        b.set(bp(band, bk::STEREO), stereo_for_step((v("Stereo Placement", 0.0).clamp(0.0, 1.0) * 5.0).round() as i64));
        b.set(bp(band, bk::PAN), (200.0 * v("Pan/Width", 0.5).clamp(0.0, 1.0) - 100.0) as f32);
        let dynamic = v("Dyn. On", 0.0) > 0.5;
        b.set(bp(band, bk::DYN_ON), on(dynamic));
        b.set(bp(band, bk::DYN_BELOW_ON), on(dynamic));
        b.set(bp(band, bk::DYN_ABOVE_ON), on(dynamic));
        b.set(bp(band, bk::DYN_THRESH), (-48.0 + 48.0 * v("Dyn. Threshold", 0.5).clamp(0.0, 1.0)) as f32);
        b.set(bp(band, bk::DYN_BELOW_RATIO), (200.0 * v("Dyn. Below Ratio", 0.5).clamp(0.0, 1.0)) as f32);
        b.set(bp(band, bk::DYN_BELOW_RANGE), (-30.0 + 60.0 * v("Dyn. Below Range", 0.5).clamp(0.0, 1.0)) as f32);
        b.set(bp(band, bk::DYN_ABOVE_RATIO), (200.0 * v("Dyn. Above Ratio", 0.5).clamp(0.0, 1.0)) as f32);
        b.set(bp(band, bk::DYN_ABOVE_RANGE), (-30.0 + 60.0 * v("Dyn. Above Range", 0.5).clamp(0.0, 1.0)) as f32);
        b.set(bp(band, bk::DYN_ATK), lookup201(&t::ATTACK_MS, v("Dyn. Attack", 0.4)).clamp(0.1, 500.0) as f32);
        b.set(bp(band, bk::DYN_REL), lookup201(&t::RELEASE_MS, v("Dyn. Release", 0.4)).clamp(1.0, 2000.0) as f32);
        b.set(bp(band, bk::DYN_TRANS), (100.0 * v("Dyn. Onsets Mix", 0.0).clamp(0.0, 1.0)) as f32);
        b.set(bp(band, bk::DYN_BLEND), (100.0 * v("Dyn. Rela. Mix", 0.0).clamp(0.0, 1.0)) as f32);
        b.set(bp(band, bk::DYN_SRC), if v("Dyn. Det. Use SideChain", 0.0) > 0.5 { 5.0 } else { 0.0 });
        b.set(bp(band, bk::DYN_REL_SRC), if v("Dyn. Rela. Use SideChain", 0.0) > 0.5 { 5.0 } else { 0.0 });
        b.set(bp(band, bk::DYN_DET_LINK), if v("Det. Free Mode On", 0.0) > 0.5 { 0.0 } else { 1.0 });
        b.set(bp(band, bk::DYN_REL_FREE), on(v("Rela. Free Mode On", 0.0) > 0.5));
        b.set(bp(band, bk::DYN_DET_FREQ), frequency_from_normalised(v("Dyn. Det. Freq.", 0.5)).clamp(20.0, 20000.0) as f32);
        b.set(bp(band, bk::DYN_DET_Q), q_from_normalised(v("Dyn. Det. Q", 0.5)).clamp(0.025, 40.0) as f32);
        b.set(bp(band, bk::DYN_REL_FREQ), frequency_from_normalised(v("Dyn. Rela. Freq.", 0.5)).clamp(20.0, 20000.0) as f32);
        b.set(bp(band, bk::DYN_REL_Q), q_from_normalised(v("Dyn. Rela. Q", 0.5)).clamp(0.025, 40.0) as f32);
        r.bands_imported += 1;
    }
    r.edits = b.edits;
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::PARAMS;

    #[test]
    fn a_used_bell_lands_on_its_band_and_unused_bands_are_cleared() {
        let cur: Vec<f32> = PARAMS.iter().map(|p| p.default).collect();
        let json = r#"{"Band1 Used": 1, "Band1 Type": 0.0423, "Band1 Gain": 0.6, "Band1 Freq.": 0.5}"#;
        let r = import(json, &cur);
        assert_eq!(r.bands_imported, 1);
        assert!(r.edits.contains(&Edit { index: bp(0, bk::TYPE), value: 0.0 })); // slot 3 is Bell
        assert!(r.edits.contains(&Edit { index: bp(0, bk::GAIN), value: 6.0 }));
        assert!(r.edits.contains(&Edit { index: bp(1, bk::ACTIVE), value: 0.0 }));
        assert!(r.edits.contains(&Edit { index: crate::params::hp(0, 1), value: 0.0 }));
        assert!(r.edits.contains(&Edit { index: crate::params::hp_out(1), value: 0.0 }));
    }

    #[test]
    fn a_file_that_is_not_an_object_is_refused() {
        let cur: Vec<f32> = PARAMS.iter().map(|p| p.default).collect();
        let r = import("[1,2]", &cur);
        assert!(r.edits.is_empty() && !r.notes.is_empty());
    }
}
