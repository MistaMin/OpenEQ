//! Global settings shared by every instance (port of Source/AppSettings.h), in the same file and
//! format the JUCE build used, so a user's settings carry over: `<PROPERTIES><VALUE name=".." val=".."/>`.
//! Each write saves at once. `OPENEQ_STORAGE` redirects the settings file and the preset folders
//! (the tests use it so they never touch the user's files).

use openplugin::core::foreign_state::xml;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

static CACHE: Mutex<Option<BTreeMap<String, String>>> = Mutex::new(None);

fn home() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

pub fn storage_override() -> Option<PathBuf> {
    std::env::var_os("OPENEQ_STORAGE").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty())
}

/// The settings file: ~/Library/Application Support/OpenEQ/OpenEQ.xml on macOS.
pub fn settings_file() -> PathBuf {
    if let Some(o) = storage_override() {
        return o.join("OpenEQ.xml");
    }
    #[cfg(target_os = "macos")]
    return home().join("Library/Application Support/OpenEQ/OpenEQ.xml");
    #[cfg(windows)]
    return std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(home).join("OpenEQ/OpenEQ.xml");
    #[cfg(not(any(target_os = "macos", windows)))]
    return home().join(".config/OpenEQ/OpenEQ.xml");
}

/// Root of the preset folders (the JUCE build's userApplicationDataDirectory/OpenEQ).
pub fn preset_root() -> PathBuf {
    if let Some(o) = storage_override() {
        return o;
    }
    #[cfg(target_os = "macos")]
    return home().join("Library/OpenEQ");
    #[cfg(windows)]
    return std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(home).join("OpenEQ");
    #[cfg(not(any(target_os = "macos", windows)))]
    return home().join(".config/OpenEQ");
}

pub fn user_preset_dir() -> PathBuf {
    let dir = preset_root().join("Presets");
    let _ = std::fs::create_dir_all(&dir);
    // One-time copy from the pre-rename folder, as the JUCE build did.
    if storage_override().is_none() {
        let legacy = preset_root().with_file_name("GodEQ");
        if legacy.is_dir() {
            let empty = std::fs::read_dir(&dir).map(|mut d| d.next().is_none()).unwrap_or(true);
            if empty {
                if let Ok(rd) = std::fs::read_dir(legacy.join("Presets")) {
                    for f in rd.flatten() {
                        let _ = std::fs::copy(f.path(), dir.join(f.file_name()));
                    }
                }
            }
            let ld = legacy.join("default.godeq");
            if ld.is_file() && !default_preset_file().is_file() {
                let _ = std::fs::copy(ld, default_preset_file());
            }
        }
    }
    dir
}

pub fn default_preset_file() -> PathBuf {
    preset_root().join("default.opeq")
}

pub fn list_user_presets() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(user_preset_dir())
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| matches!(p.extension().and_then(|e| e.to_str()), Some("opeq") | Some("godeq"))).collect())
        .unwrap_or_default();
    v.sort();
    v
}

fn load_map() -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    if let Ok(bytes) = std::fs::read(settings_file()) {
        if let Ok(root) = xml::parse(&bytes) {
            for v in root.children_named("VALUE") {
                if let (Some(n), Some(val)) = (v.attr("name"), v.attr("val")) {
                    m.insert(n.to_string(), val.to_string());
                }
            }
        }
    }
    m
}

fn with_map<R>(f: impl FnOnce(&mut BTreeMap<String, String>) -> R) -> R {
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        *g = Some(load_map());
    }
    f(g.as_mut().expect("loaded above"))
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn save(m: &BTreeMap<String, String>) {
    let mut o = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\n<PROPERTIES>\n");
    for (k, v) in m {
        o.push_str(&format!("  <VALUE name=\"{}\" val=\"{}\"/>\n", esc(k), esc(v)));
    }
    o.push_str("</PROPERTIES>\n");
    let path = settings_file();
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let tmp = path.with_extension("xml.tmp");
    if std::fs::write(&tmp, o).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

pub fn get_str(key: &str, default: &str) -> String {
    with_map(|m| m.get(key).cloned()).unwrap_or_else(|| default.to_string())
}

pub fn set_str(key: &str, value: &str) {
    with_map(|m| {
        m.insert(key.to_string(), value.to_string());
        save(m);
    });
}

pub fn get_f64(key: &str, default: f64) -> f64 {
    with_map(|m| m.get(key).and_then(|v| v.trim().parse().ok())).unwrap_or(default)
}
pub fn get_i32(key: &str, default: i32) -> i32 {
    with_map(|m| m.get(key).and_then(|v| v.trim().parse::<f64>().ok())).map(|v| v as i32).unwrap_or(default)
}
pub fn get_bool(key: &str, default: bool) -> bool {
    with_map(|m| m.get(key).map(|v| matches!(v.trim(), "1" | "true" | "True"))).unwrap_or(default)
}
pub fn set_f64(key: &str, v: f64) {
    set_str(key, &format!("{v}"));
}
pub fn set_i32(key: &str, v: i32) {
    set_str(key, &v.to_string());
}
pub fn set_bool(key: &str, v: bool) {
    set_str(key, if v { "1" } else { "0" });
}

pub fn reset_to_defaults() {
    with_map(|m| {
        m.clear();
        save(m);
    });
}

// The typed accessors of the JUCE build, same keys and limits.
pub fn reverse_wheel() -> bool {
    get_bool("reverseWheel", false)
}
pub fn knob_drag_speed() -> f32 {
    (get_f64("knobDragSpeed", 100.0) as f32).clamp(25.0, 400.0)
}
pub fn gui_scale_percent() -> i32 {
    let v = get_i32("guiScalePercent", 100);
    let mut best = 100;
    for s in [80, 90, 100, 110, 125, 150] {
        if (s - v).abs() < (best - v).abs() {
            best = s;
        }
    }
    best
}
pub fn wheel_invert_modifier() -> i32 {
    get_i32("wheelInvertModifier", 8)
}
pub fn spectrum_centre_hz() -> f32 {
    (get_f64("spectrumCentreHz", 547.722_595_214_843_8) as f32).clamp(20.0, 20000.0)
}
pub fn fine_tune_modifier() -> i32 {
    get_i32("fineTuneModifier", 1)
}
pub fn knob_reset_modifier() -> i32 {
    get_i32("knobResetModifier", 8)
}
pub fn knob_double_click_action() -> i32 {
    get_i32("knobDoubleClickAction", 0).clamp(0, 1)
}
pub fn knob_wheel_speed() -> f32 {
    (get_f64("knobWheelSpeed", 100.0) as f32).clamp(25.0, 400.0)
}
pub fn knob_speed_factor(control: i32, wheel: bool) -> f32 {
    (get_f64(&format!("knobSpeed.{control}.{}", if wheel { "wheel" } else { "drag" }), 1.0) as f32).clamp(0.1, 4.0)
}
pub fn set_knob_speed_factor(control: i32, wheel: bool, f: f32) {
    set_f64(&format!("knobSpeed.{control}.{}", if wheel { "wheel" } else { "drag" }), f.clamp(0.1, 4.0) as f64);
}
pub fn gain_knob_follows_display_range() -> bool {
    get_bool("gainKnobFollowsDisplayRange", false)
}
pub fn gain_knob_speed_follows_display_range() -> bool {
    get_bool("gainKnobSpeedFollowsDisplayRange", false)
}
pub fn ctrl_right_click_deletes_band() -> bool {
    get_bool("ctrlRightClickDeletesBand", true)
}
pub fn double_right_click_grab() -> bool {
    get_bool("doubleRightClickGrab", true)
}
pub fn default_stereo_mode() -> i32 {
    get_i32("defaultStereoMode", 0).clamp(0, 5)
}
pub fn new_band_stereo_rule() -> i32 {
    get_i32("newBandStereoRule", 0).clamp(0, 2)
}
pub fn last_created_stereo_mode() -> i32 {
    get_i32("lastCreatedStereoMode", 0).clamp(0, 5)
}
pub fn show_band_numbers() -> bool {
    get_bool("showBandNumbers", false)
}
pub fn show_floating_remove_button() -> bool {
    get_bool("showFloatingRemoveButton", false)
}
pub fn show_cursor_axes() -> bool {
    get_bool("showCursorAxes", false)
}
pub fn show_selected_band_info() -> bool {
    get_bool("showSelectedBandInfo", true)
}
/// 0 all, 1 monitor only, 2 off.
pub fn floating_controller() -> i32 {
    get_i32("floatingController", 0).clamp(0, 2)
}
/// 0 Graphite, 1 Light, 2 High contrast.
pub fn theme_index() -> i32 {
    get_i32("theme", 0).clamp(0, 2)
}
pub fn custom_theme_file() -> String {
    get_str("customThemeFile", "")
}
pub fn analyzer_refresh_hz() -> i32 {
    get_i32("analyzerRefreshHz", 30).clamp(15, 60)
}
pub fn favourite_types() -> Vec<i32> {
    get_str("favouriteTypes", "").split(',').filter(|s| !s.is_empty()).filter_map(|s| s.trim().parse().ok()).collect()
}
pub fn set_favourite_types(t: &[i32]) {
    set_str("favouriteTypes", &t.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(","));
}

/// The graph's displayed dB range, shared by every editor in the process (not saved).
pub static DISPLAY_RANGE_DB: crate::shared::AtomicF32 = crate::shared::AtomicF32::new_const(30.0);
