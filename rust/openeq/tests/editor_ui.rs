//! The editor, headless: its layout at every window size the host may give it, the inspector tabs,
//! band strip and keys, the popovers, the three themes, and PNG snapshots of the main views.
//!
//! Each editor test runs again in a child process with OPENEQ_STORAGE set to an empty folder, so
//! the editor reads default settings, writes none of the user's files, and has the process-wide
//! theme and instance list to itself. (Setting the variable in this process would need unsafe.)
//!
//! The headless rasterizer costs pixels x path points, and a live spectrum has thousands of points,
//! so frames needed only for their hit regions are painted small. Full-size snapshots, about ten
//! seconds each, are painted and written only when OPENEQ_RUST_UI_CAPTURE_DIR names a folder:
//! `OPENEQ_RUST_UI_CAPTURE_DIR=<dir> cargo test --test editor_ui render_ui_snapshots`.
//! The frame-time gate is `frame_cost`, ignored in a plain run: `cargo test --release --test editor_ui frame_cost -- --ignored --nocapture`.

use openeq::controller::is_band_used;
use openeq::editor::{theme, DynView, OpenEqEditor, Tab};
use openeq::params::{band as bk, bp, g, hp, hp_out, NUM_BANDS};
use openeq::shared::Shared;
use openeq::OpenEQ;
use openplugin::core::editor::{Key, Modifiers};
use openplugin::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

// The editor's button ids (src/editor/actions.rs), which the crate does not export.
const B_SETTINGS: i32 = 2;
const B_KEYS: i32 = 13;
const B_ENGINE: i32 = 28;
const B_IO: i32 = 29;
const B_BAND_ADD: i32 = 30;
const B_BAND_DEL: i32 = 31;
const B_TAB0: i32 = 100;
const B_DYN_VIEW0: i32 = 110;
const B_BAND_PILL0: i32 = 500;

const TABS: [Tab; 6] = [Tab::Eq, Tab::Dyn, Tab::Split, Tab::Spec, Tab::List, Tab::Harm];
const CHILD: &str = "OPENEQ_EDITOR_UI_CHILD";
/// Paint scale of a frame needed only for its hit regions, which are in points at any scale: the
/// smallest the canvas paints at.
const QUICK: f32 = 0.25;
/// The window sizes the host may give the editor: the minimum, the usual one and the largest.
const SIZES: [(u32, u32); 3] = [(1100, 640), (1500, 860), (1900, 1200)];
/// The pages of the frame-time gate, by the ids that `PAGES=` takes.
const PAGES: [&str; 13] = ["eq", "dyn-main", "dyn-detector", "split", "reso", "list", "harm", "engine", "io", "settings", "water", "spectro", "spec3d"];
/// Ticks of 30 Hz audio before a page is timed. The analyzer runs at least every second tick, so
/// this fills the 240-row spectrogram.
const WARMUP: usize = 480;
const FRAMES: usize = 15;

/// In the parent: runs `test` in a child process (see the top of the file), fails if it failed,
/// and returns true. In the child: returns false, and the test runs.
fn in_child(test: &str) -> bool {
    if std::env::var_os(CHILD).is_some() {
        return false;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("editor_ui-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch settings folder");
    // The child runs ignored tests too, so that frame_cost, which is ignored in a plain run, runs.
    let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([test, "--exact", "--nocapture", "--test-threads=1", "--include-ignored"])
        .env(CHILD, "1")
        .env("OPENEQ_STORAGE", &dir)
        .output()
        .expect("run the test binary");
    let _ = std::fs::remove_dir_all(&dir);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{test} failed:\n{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    print!("{stdout}");
    true
}

fn shared(plugin: &OpenEQ) -> Arc<Shared> {
    plugin.editor_state().and_then(|s| s.downcast::<Shared>().ok()).expect("OpenEQ hands its editor the shared state")
}

/// An editor bound to `plugin`, at `w` x `h`, painted once so its controls exist.
fn open(plugin: &OpenEQ, w: u32, h: u32) -> OpenEqEditor {
    let mut ed = OpenEqEditor::new(EditorHost::detached());
    ed.bind(plugin.editor_state());
    ed.resize(w, h);
    frame(&mut ed);
    ed
}

fn frame(ed: &mut OpenEqEditor) {
    ed.tick(1.0 / 60.0);
    let _ = ed.render(QUICK);
}

fn click(ed: &mut OpenEqEditor, id: i32) {
    let (x, y) = ed.button_center(id).unwrap_or_else(|| panic!("button {id} is not drawn"));
    ed.mouse_down(x, y, 1);
    ed.mouse_up(x, y);
    frame(ed);
}

fn key(ed: &mut OpenEqEditor, k: Key) {
    ed.key_down(k, Modifiers::NONE);
    frame(ed);
}

fn used_bands(sh: &Shared) -> Vec<usize> {
    let v = sh.all_values();
    (0..NUM_BANDS).filter(|&b| is_band_used(&v, b)).collect()
}

/// A point of the plot no control covers, above the 0 dB line where the default bands sit.
fn empty_graph_point(ed: &OpenEqEditor) -> (f32, f32) {
    let p = ed.plot_bounds();
    let regions = ed.regions_bounds();
    (1..10)
        .flat_map(|i| (1..4).map(move |j| (p.0 + p.2 * i as f32 / 10.0, p.1 + p.3 * j as f32 / 10.0)))
        .find(|&(x, y)| !regions.iter().any(|r| x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3))
        .expect("empty graph space")
}

/// Mean Rec. 709 luma of a 0x00RRGGBB frame, 0 to 255.
fn mean_luma(pixels: &[u32]) -> f64 {
    let sum: f64 = pixels.iter().map(|&p| 0.2126 * ((p >> 16) & 255) as f64 + 0.7152 * ((p >> 8) & 255) as f64 + 0.0722 * (p & 255) as f64).sum();
    sum / pixels.len().max(1) as f64
}

/// `frames` samples of live stereo noise, fed in host-sized blocks.
fn feed(plugin: &mut OpenEQ, seed: &mut u32, frames: usize) {
    for start in (0..frames).step_by(512) {
        let n = (frames - start).min(512);
        let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
        for (a, b) in l.iter_mut().zip(r.iter_mut()) {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *a = ((*seed >> 8) as f32 / 16_777_216.0 - 0.5) * 0.4;
            *b = *a;
        }
        let mut io: [&mut [f32]; 2] = [&mut l, &mut r];
        plugin.process(&mut io, n);
    }
}

/// A fresh plugin with the five bells of the live benchmark, after 40 blocks of noise.
fn five_bells(seed: &mut u32) -> OpenEQ {
    let mut plugin = OpenEQ::default();
    plugin.prepare(48_000.0, 512, 2);
    for (i, freq, gain) in [(0usize, 80.0, 4.0), (1, 250.0, -3.0), (2, 1000.0, 3.0), (3, 3200.0, -2.5), (4, 8000.0, 2.0)] {
        plugin.set_param_index(bp(i, bk::ACTIVE), 1.0);
        plugin.set_param_index(bp(i, bk::SHOWN), 1.0);
        plugin.set_param_index(bp(i, bk::TYPE), 0.0);
        plugin.set_param_index(bp(i, bk::FREQ), freq);
        plugin.set_param_index(bp(i, bk::GAIN), gain);
    }
    for _ in 0..40 {
        feed(&mut plugin, seed, 512);
    }
    plugin
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    if v.is_empty() {
        return 0.0;
    }
    let mid = v.len() / 2;
    if v.len().is_multiple_of(2) { (v[mid - 1] + v[mid]) * 0.5 } else { v[mid] }
}

/// One host frame at `scale`: tick, damage, then render when anything changed. Returns its
/// milliseconds and the share of the window the damage covers.
fn timed_frame(ed: &mut OpenEqEditor, scale: f32) -> (f64, f64) {
    let t = Instant::now();
    ed.tick(1.0 / 30.0);
    let (w, h) = ed.size();
    let share = match ed.damage() {
        Some(rects) if rects.is_empty() => 0.0,
        Some(rects) => rects.iter().map(|r| f64::from(r.w * r.h)).sum::<f64>() / (f64::from(w) * f64::from(h)),
        None => 1.0,
    };
    if share > 0.0 {
        let _ = ed.render(scale);
    }
    (t.elapsed().as_secs_f64() * 1000.0, share.min(1.0))
}

/// The centre of the control whose tooltip starts with `prefix`, for the controls without an id here.
fn tip_centre(ed: &OpenEqEditor, prefix: &str) -> (f32, f32) {
    let t = ed.tooltips().into_iter().find(|t| t.text.starts_with(prefix)).unwrap_or_else(|| panic!("no control tipped {prefix:?}"));
    (t.rect.x + t.rect.w * 0.5, t.rect.y + t.rect.h * 0.5)
}

fn click_tip(ed: &mut OpenEqEditor, prefix: &str) {
    let (x, y) = tip_centre(ed, prefix);
    ed.mouse_down(x, y, 1);
    ed.mouse_up(x, y);
    frame(ed);
}

/// Steps the analyzer view `steps` times with the wheel over its key: POST, PRE, SIDE, WATER, SPECTRO, SPEC 3D.
fn wheel_view(ed: &mut OpenEqEditor, steps: usize) {
    let (x, y) = tip_centre(ed, "Analyzer view");
    for _ in 0..steps {
        ed.wheel(x, y, -1.0);
    }
    frame(ed);
}

/// Brings `ed` to `page` as a user would: a key, a click on a tipped control, or wheel steps.
fn goto(ed: &mut OpenEqEditor, page: &str) {
    match page {
        "eq" => {}
        "dyn-main" => key(ed, Key::Char('2')),
        "dyn-detector" => {
            key(ed, Key::Char('2'));
            click_tip(ed, "Detector filter");
        }
        "split" => key(ed, Key::Char('3')),
        "reso" => key(ed, Key::Char('4')),
        "list" => key(ed, Key::Char('5')),
        "harm" => key(ed, Key::Char('6')),
        "engine" => key(ed, Key::Char('e')),
        "io" => key(ed, Key::Char('i')),
        "settings" => click_tip(ed, "Global settings"),
        "water" => wheel_view(ed, 3),
        "spectro" => wheel_view(ed, 4),
        "spec3d" => wheel_view(ed, 5),
        _ => panic!("unknown page {page:?}; pages are {PAGES:?}"),
    }
}

/// `blocks` 512-sample blocks of tones over quiet noise, from sample `at`; returns the next sample.
fn tones(plugin: &mut OpenEQ, seed: &mut u32, mut at: usize, blocks: usize) -> usize {
    for _ in 0..blocks {
        let mut ch = [vec![0.0f32; 512], vec![0.0f32; 512]];
        for i in 0..512 {
            let t = (at + i) as f32 / 48000.0 * std::f32::consts::TAU;
            let tone = 0.22 * (t * 110.0).sin() + 0.16 * (t * 440.0).sin() + 0.12 * (t * 1000.0).sin() + 0.08 * (t * 3200.0).sin() + 0.05 * (t * 8000.0).sin();
            for (c, out) in ch.iter_mut().enumerate() {
                *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                out[i] = tone * (1.0 - 0.1 * c as f32) + 0.06 * ((*seed >> 8) as f32 / 16_777_216.0 - 0.5);
            }
        }
        let mut io: Vec<&mut [f32]> = ch.iter_mut().map(|c| c.as_mut_slice()).collect();
        plugin.process(&mut io, 512);
        at += 512;
    }
    at
}

/// `ticks` host ticks at 30 Hz, each after three blocks of tones, so the analyzer fills its trace.
fn play(ed: &mut OpenEqEditor, plugin: &mut OpenEQ, seed: &mut u32, mut at: usize, ticks: usize) -> usize {
    for _ in 0..ticks {
        at = tones(plugin, seed, at, 3);
        ed.tick(1.0 / 30.0);
    }
    at
}

#[test]
fn layout_fits_all_window_sizes() {
    if in_child("layout_fits_all_window_sizes") {
        return;
    }
    let plugin = OpenEQ::default();
    let mut ed = open(&plugin, 1500, 860);
    for (w, h) in SIZES {
        ed.resize(w, h);
        ed.tick(1.0 / 60.0);
        let f = ed.render(1.0);
        assert_eq!((f.width, f.height), (w as usize, h as usize));
        assert_eq!(f.pixels.len(), f.width * f.height);
        assert!(f.pixels.iter().any(|&p| p != f.pixels[0]), "{w}x{h}: the frame is one colour");
        let gb = ed.graph_bounds();
        assert!(gb.2 >= 0.90 * w as f32, "{w}x{h}: the graph is {} wide", gb.2);
        let (wf, hf) = (w as f32, h as f32);
        for r in ed.regions_bounds() {
            assert!([r.0, r.1, r.2, r.3].iter().all(|v| v.is_finite()) && r.2 > 0.0 && r.3 > 0.0, "{w}x{h}: region {r:?}");
            assert!(r.0 >= -2.0 && r.1 >= -2.0 && r.0 + r.2 <= wf + 2.0 && r.1 + r.3 <= hf + 2.0, "{w}x{h}: region {r:?} leaves the window");
        }
    }
}

#[test]
fn inspector_tabs_constant_height_and_band_navigation() {
    if in_child("inspector_tabs_constant_height_and_band_navigation") {
        return;
    }
    let plugin = OpenEQ::default();
    let sh = shared(&plugin);
    let mut ed = open(&plugin, 1500, 860);
    for (w, h) in SIZES {
        ed.resize(w, h);
        frame(&mut ed);
        let mut height = None;
        for (i, t) in TABS.iter().enumerate() {
            click(&mut ed, B_TAB0 + i as i32);
            assert_eq!(ed.current_tab(), *t, "{w}x{h}");
            assert!(ed.is_inspector_open(), "{t:?} at {w}x{h}");
            let inspector = ed.inspector_bounds().3;
            assert_eq!(*height.get_or_insert(inspector), inspector, "the inspector changes height on {t:?} at {w}x{h}");
        }
    }
    ed.resize(1500, 860);
    frame(&mut ed);

    click(&mut ed, B_TAB0 + 1);
    click(&mut ed, B_DYN_VIEW0 + 1);
    assert_eq!(ed.current_dyn_view(), DynView::Detector);
    click(&mut ed, B_DYN_VIEW0);
    assert_eq!(ed.current_dyn_view(), DynView::Main);

    // The band strip: + adds a band and selects it, a pill selects its band, - removes the selected one.
    let before = used_bands(&sh);
    click(&mut ed, B_BAND_ADD);
    let added = ed.selected_band();
    assert!(!before.contains(&added) && used_bands(&sh).contains(&added), "+ selected band {added}; bands before {before:?}, after {:?}", used_bands(&sh));
    click(&mut ed, B_BAND_PILL0);
    assert_eq!(ed.selected_band(), 0);
    click(&mut ed, B_BAND_DEL);
    let after = used_bands(&sh);
    assert!(!after.contains(&0) && after.contains(&added), "- left bands {after:?}");

    // Keys: 1 to 6 pick the tabs; Space, E, I and K toggle the inspector, the engine and I/O
    // popovers and the keyboard; Escape closes the settings sheet.
    for (c, t) in ['1', '2', '3', '4', '5', '6'].into_iter().zip(TABS) {
        key(&mut ed, Key::Char(c));
        assert_eq!(ed.current_tab(), t, "key {c}");
    }
    for _ in 0..2 {
        let open = ed.is_inspector_open();
        key(&mut ed, Key::Space);
        assert_eq!(ed.is_inspector_open(), !open, "Space");
    }
    let state = |ed: &OpenEqEditor, c: char| match c {
        'e' => ed.is_engine_open(),
        'i' => ed.is_io_open(),
        _ => ed.is_keys_visible(),
    };
    for c in ['e', 'i', 'k'] {
        for _ in 0..2 {
            let was = state(&ed, c);
            key(&mut ed, Key::Char(c));
            assert_eq!(state(&ed, c), !was, "key {c}");
        }
    }
    click(&mut ed, B_SETTINGS);
    assert!(ed.is_settings_open());
    key(&mut ed, Key::Escape);
    assert!(!ed.is_settings_open(), "Escape");
}

/// Lets the nodes ease to their values (60 ms), then paints.
fn settle(ed: &mut OpenEqEditor) {
    for _ in 0..60 {
        ed.tick(1.0 / 60.0);
    }
    frame(ed);
}

/// Where the node of band `b` is drawn, at the default 30 dB display range.
fn node(ed: &OpenEqEditor, sh: &Shared, b: usize) -> (f32, f32) {
    let (v, p) = (sh.all_values(), ed.plot_bounds());
    (p.0 + p.2 * (v[bp(b, bk::FREQ)] / 20.0).log10() / 3.0, p.1 + p.3 * (0.5 - v[bp(b, bk::GAIN)] / 60.0))
}

fn click_node(ed: &mut OpenEqEditor, sh: &Shared, b: usize, modifiers: Modifiers) {
    let (x, y) = node(ed, sh, b);
    ed.modifiers_changed(modifiers);
    ed.mouse_down(x, y, 1);
    ed.mouse_up(x, y);
    ed.modifiers_changed(Modifiers::NONE);
    settle(ed);
}

/// Double-clicks empty graph space, which creates a band there.
fn create_band(ed: &mut OpenEqEditor) {
    let (x, y) = empty_graph_point(ed);
    for clicks in [1, 2] {
        ed.mouse_down(x, y, clicks);
        ed.mouse_up(x, y);
    }
    settle(ed);
}

const SHIFT: Modifiers = Modifiers { shift: true, ..Modifiers::NONE };
const COMMAND: Modifiers = Modifiers { command: true, ..Modifiers::NONE };

/// Delete and Backspace remove the bands shown as selected, however they were chosen. Every case
/// starts with bands 1 to 3 (0 to 2 here) and a click on band 2's node.
#[test]
fn delete_removes_the_bands_shown_as_selected() {
    if in_child("delete_removes_the_bands_shown_as_selected") {
        return;
    }
    type Choose = fn(&mut OpenEqEditor, &Shared);
    let cases: [(&str, Choose, &[usize]); 14] = [
        ("node", |_, _| {}, &[1]),
        ("new band", |ed, _| create_band(ed), &[3]),
        ("+ key", |ed, _| click(ed, B_BAND_ADD), &[3]),
        ("strip pill", |ed, _| click(ed, B_BAND_PILL0 + 2), &[2]),
        ("Right key", |ed, _| key(ed, Key::Right), &[2]),
        ("Left key", |ed, _| key(ed, Key::Left), &[0]),
        ("duplicate", |ed, _| { ed.key_down(Key::Char('d'), COMMAND); }, &[3]),
        ("paste after a pill", |ed, _| {
            ed.key_down(Key::Char('c'), COMMAND);
            click(ed, B_BAND_PILL0 + 2);
            ed.key_down(Key::Char('v'), COMMAND);
        }, &[2]),
        ("right-click", |ed, sh| {
            let (x, y) = node(ed, sh, 2);
            ed.right_mouse_down(x, y);
            key(ed, Key::Escape);
        }, &[2]),
        ("two nodes", |ed, sh| click_node(ed, sh, 2, SHIFT), &[1, 2]),
        ("all nodes", |ed, sh| {
            click_node(ed, sh, 2, SHIFT);
            click_node(ed, sh, 0, SHIFT);
        }, &[0, 1, 2]),
        ("pill and node", |ed, sh| {
            click(ed, B_BAND_PILL0);
            click_node(ed, sh, 2, SHIFT);
        }, &[0, 2]),
        ("new band and node", |ed, sh| {
            create_band(ed);
            click_node(ed, sh, 0, SHIFT);
        }, &[0, 3]),
        ("pill after two nodes", |ed, sh| {
            click_node(ed, sh, 2, SHIFT);
            click(ed, B_BAND_PILL0);
        }, &[0]),
    ];
    let mut wrong = Vec::new();
    for (name, choose, want) in cases {
        for k in [Key::Delete, Key::Backspace] {
            let plugin = OpenEQ::default();
            let sh = shared(&plugin);
            let mut ed = open(&plugin, 1500, 860);
            settle(&mut ed);
            click_node(&mut ed, &sh, 1, Modifiers::NONE);
            choose(&mut ed, &sh);
            settle(&mut ed);
            let before = used_bands(&sh);
            assert_eq!(ed.selected_bands(), want, "{name}: shown as selected");
            key(&mut ed, k);
            let after = used_bands(&sh);
            let gone: Vec<usize> = before.iter().copied().filter(|b| !after.contains(b)).collect();
            if gone != want {
                wrong.push(format!("{name}, {k:?}: removed {gone:?}, selected {want:?}"));
            }
            ed.key_down(Key::Char('z'), COMMAND);
            settle(&mut ed);
            assert_eq!(used_bands(&sh), before, "{name}, {k:?}: one undo brings the bands back");
            let shown = ed.selected_bands();
            key(&mut ed, k);
            let left: Vec<usize> = before.iter().copied().filter(|b| !shown.contains(b)).collect();
            assert_eq!(used_bands(&sh), left, "{name}, {k:?}: again after the undo, with {shown:?} selected");
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// A drag moves the selected bands and no other, least of all one that has been removed.
#[test]
fn drag_moves_the_bands_shown_as_selected() {
    if in_child("drag_moves_the_bands_shown_as_selected") {
        return;
    }
    let plugin = OpenEQ::default();
    let sh = shared(&plugin);
    let mut ed = open(&plugin, 1500, 860);
    settle(&mut ed);
    let drag = |ed: &mut OpenEqEditor, b: usize, modifiers: Modifiers| -> Vec<usize> {
        let ((x, y), was) = (node(ed, &sh, b), sh.all_values());
        ed.modifiers_changed(modifiers);
        ed.mouse_down(x, y, 1);
        ed.mouse_move(x + 20.0, y - 40.0);
        ed.mouse_up(x + 20.0, y - 40.0);
        ed.modifiers_changed(Modifiers::NONE);
        settle(ed);
        let now = sh.all_values();
        (0..NUM_BANDS).filter(|&i| [bk::FREQ, bk::GAIN].iter().any(|&k| now[bp(i, k)] != was[bp(i, k)])).collect()
    };
    // A pill replaces the pair the nodes selected; a click on one of a pair keeps both.
    assert_eq!(drag(&mut ed, 1, Modifiers::NONE), [1]);
    assert_eq!(drag(&mut ed, 2, SHIFT), [1, 2]);
    assert_eq!(drag(&mut ed, 1, Modifiers::NONE), [1, 2]);
    assert_eq!(ed.selected_bands(), [1, 2]);
    click(&mut ed, B_BAND_PILL0 + 1);
    assert_eq!(drag(&mut ed, 1, Modifiers::NONE), [1]);
    // A new band is dragged alone, and stays put once undo has removed it.
    create_band(&mut ed);
    assert_eq!(drag(&mut ed, 3, SHIFT), [3]);
    for _ in 0..2 {
        ed.key_down(Key::Char('z'), COMMAND);
    }
    settle(&mut ed);
    assert_eq!(used_bands(&sh), [0, 1, 2]);
    assert_eq!(drag(&mut ed, 0, SHIFT), [0]);
    // The band the remove key goes on to was not chosen: it stays when another is dragged.
    click(&mut ed, B_BAND_DEL);
    assert_eq!(ed.selected_bands(), [1]);
    assert_eq!(drag(&mut ed, 2, SHIFT), [2]);
}

#[test]
fn popovers_toggle_and_dismiss() {
    if in_child("popovers_toggle_and_dismiss") {
        return;
    }
    let plugin = OpenEQ::default();
    for (w, h) in SIZES {
        let mut ed = open(&plugin, w, h);
        click(&mut ed, B_ENGINE);
        assert!(ed.is_engine_open() && !ed.is_io_open(), "{w}x{h}");
        click(&mut ed, B_IO);
        assert!(ed.is_io_open() && !ed.is_engine_open(), "{w}x{h}");
        let (x, y) = empty_graph_point(&ed);
        ed.mouse_down(x, y, 1);
        ed.mouse_up(x, y);
        frame(&mut ed);
        assert!(!ed.is_io_open() && !ed.is_engine_open(), "{w}x{h}: a click on the graph at ({x}, {y}) left a popover open");
    }
}

#[test]
fn all_three_themes_render_cleanly() {
    if in_child("all_three_themes_render_cleanly") {
        return;
    }
    let plugin = OpenEQ::default();
    for (w, h) in SIZES {
        let mut ed = open(&plugin, w, h);
        let mut luma = [0.0f64; 3];
        for (i, l) in luma.iter_mut().enumerate() {
            theme::apply(i as i32);
            ed.tick(1.0 / 60.0);
            let f = ed.render(1.0);
            assert_eq!(f.pixels.len(), f.width * f.height);
            assert!(f.pixels.iter().any(|&p| p != f.pixels[0]), "{w}x{h} theme {i}: the frame is one colour");
            *l = mean_luma(f.pixels);
        }
        assert!(luma[1] > luma[0] + 60.0 && luma[1] > luma[2] + 60.0, "{w}x{h}: Light is not clearly brighter: Graphite {:.0}, Light {:.0}, High contrast {:.0}", luma[0], luma[1], luma[2]);
    }
    theme::apply(0);
}

#[test]
fn render_ui_snapshots() {
    if in_child("render_ui_snapshots") {
        return;
    }
    let dir = std::env::var_os("OPENEQ_RUST_UI_CAPTURE_DIR").filter(|d| !d.is_empty()).map(PathBuf::from);
    if let Some(d) = &dir {
        std::fs::create_dir_all(d).expect("capture folder");
    }

    // Five bands: a low shelf, a dynamic bell, a split bell, a cut and a high shelf, the resonance
    // suppressor at 45 %, and harmonics on the first and third bands and on the main output.
    let mut plugin = OpenEQ::default();
    for (b, (ty, hz, db)) in [(1.0, 80.0, 2.0), (0.0, 250.0, -2.5), (0.0, 1000.0, 3.5), (0.0, 3500.0, -1.5), (2.0, 10000.0, 2.0)].into_iter().enumerate() {
        for (k, v) in [(bk::TYPE, ty), (bk::FREQ, hz), (bk::GAIN, db), (bk::ACTIVE, 1.0), (bk::SHOWN, 1.0)] {
            plugin.set_param_index(bp(b, k), v);
        }
    }
    for (i, v) in [(bp(1, bk::DYN_ON), 1.0), (bp(1, bk::DYN_ABOVE_ON), 1.0), (bp(2, bk::SPLIT_ON), 1.0), (bp(2, bk::SPLIT_TRANS), 4.0), (bp(2, bk::SPLIT_TAIL), -2.0), (g::SPECTRAL_AMOUNT, 0.45), (hp(0, 1), 20.0), (hp(2, 0), 35.0), (hp(2, 2), 15.0), (g::DRIVE, 0.2), (hp_out(0), 25.0), (hp_out(1), 10.0)] {
        plugin.set_param_index(i, v);
    }
    plugin.prepare(48000.0, 512, 2);
    // A second of tones over quiet noise, so the spectrum, the meters and the suppressor move.
    let mut seed = 0x2545_f491u32;
    let mut at = tones(&mut plugin, &mut seed, 0, 60);

    let mut ed = open(&plugin, 1500, 860);
    theme::apply(0);
    key(&mut ed, Key::Right);
    key(&mut ed, Key::Right);
    assert_eq!(ed.selected_band(), 2, "Right steps to band 3");
    // Nodes fade in over real time (80 ms easing) and the analyzer blends over ticks.
    for _ in 0..6 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        for _ in 0..5 {
            ed.tick(1.0 / 60.0);
        }
    }

    let shot = |ed: &mut OpenEqEditor, name: &str| {
        ed.tick(1.0 / 60.0);
        let f = ed.render(if dir.is_some() { 1.0 } else { QUICK });
        assert!(f.pixels.len() == f.width * f.height && f.pixels.iter().any(|&p| p != f.pixels[0]), "{name}: an empty frame");
        if let Some(d) = &dir {
            std::fs::write(d.join(name), png(f.width, f.height, f.pixels)).expect(name);
        }
    };
    shot(&mut ed, "01-graphite-eq.png");
    click(&mut ed, B_TAB0 + 1);
    click(&mut ed, B_DYN_VIEW0);
    shot(&mut ed, "02-graphite-dyn-main.png");
    click(&mut ed, B_DYN_VIEW0 + 1);
    shot(&mut ed, "03-graphite-dyn-detector.png");
    click(&mut ed, B_TAB0 + 2);
    shot(&mut ed, "04-graphite-split.png");
    click(&mut ed, B_TAB0 + 3);
    shot(&mut ed, "05-graphite-reso.png");
    click(&mut ed, B_TAB0 + 5);
    shot(&mut ed, "18-graphite-harm.png");

    click(&mut ed, B_TAB0);
    theme::apply(1);
    shot(&mut ed, "11-light-eq.png");
    theme::apply(2);
    shot(&mut ed, "12-high-contrast-eq.png");
    theme::apply(0);
    ed.resize(1100, 640);
    shot(&mut ed, "10-graphite-min-1100x640.png");
    ed.resize(1500, 860);
    frame(&mut ed);
    key(&mut ed, Key::Space);
    assert!(!ed.is_inspector_open());
    click(&mut ed, B_KEYS);
    assert!(ed.is_keys_visible());
    shot(&mut ed, "09-graphite-collapsed-keys.png");
    key(&mut ed, Key::Space);
    click(&mut ed, B_KEYS);

    // Views that need the redesigned shell: the List tab and the two popovers.
    click(&mut ed, B_TAB0 + 4);
    shot(&mut ed, "06-graphite-list.png");
    click(&mut ed, B_ENGINE);
    shot(&mut ed, "07-graphite-engine-popover.png");
    click(&mut ed, B_IO);
    shot(&mut ed, "08-graphite-io-popover.png");

    // The settings sheet, then the analyzer's three views on the EQ tab, each after a few seconds of
    // tones so its trace is full.
    key(&mut ed, Key::Char('1'));
    key(&mut ed, Key::Char('i'));
    click_tip(&mut ed, "Global settings");
    shot(&mut ed, "13-graphite-settings.png");
    key(&mut ed, Key::Escape);
    wheel_view(&mut ed, 3);
    at = play(&mut ed, &mut plugin, &mut seed, at, 480);
    shot(&mut ed, "14-graphite-water.png");
    wheel_view(&mut ed, 1);
    at = play(&mut ed, &mut plugin, &mut seed, at, 480);
    shot(&mut ed, "15-graphite-spectro.png");
    wheel_view(&mut ed, 1);
    play(&mut ed, &mut plugin, &mut seed, at, 480);
    shot(&mut ed, "16-graphite-spec3d.png");

    // Back to POST, at the largest window size.
    wheel_view(&mut ed, 1);
    ed.resize(1900, 1200);
    shot(&mut ed, "17-graphite-max-1900x1200.png");

    // The harmonics page, the output's harmonics and the list's marks, in every theme at the smallest and largest size.
    click(&mut ed, B_TAB0 + 5);
    for (w, h) in [SIZES[0], SIZES[2]] {
        ed.resize(w, h);
        for (i, name) in ["graphite", "light", "high-contrast"].into_iter().enumerate() {
            theme::apply(i as i32);
            shot(&mut ed, &format!("18-{name}-harm-{w}x{h}.png"));
            key(&mut ed, Key::Char('i'));
            shot(&mut ed, &format!("19-{name}-io-popover-{w}x{h}.png"));
            key(&mut ed, Key::Char('i'));
            key(&mut ed, Key::Char('5'));
            shot(&mut ed, &format!("20-{name}-list-{w}x{h}.png"));
            key(&mut ed, Key::Space);
            shot(&mut ed, &format!("21-{name}-closed-{w}x{h}.png"));
            key(&mut ed, Key::Char('6'));
        }
    }
    theme::apply(0);
}

/// A settled editor matches a full repaint, and a clean tick keeps those pixels.
#[test]
fn settled_frame_matches_a_full_repaint() {
    if in_child("settled_frame_matches_a_full_repaint") {
        return;
    }
    let mut plugin = OpenEQ::default();
    plugin.prepare(48_000.0, 512, 2);
    for (w, h) in SIZES {
        let mut ed = OpenEqEditor::new(EditorHost::detached());
        ed.bind(plugin.editor_state());
        ed.resize(w, h);
        for _ in 0..180 {
            ed.tick(1.0 / 60.0);
        }
        let _ = ed.render(QUICK);
        for _ in 0..40 {
            ed.tick(1.0 / 60.0);
            let _ = ed.render(QUICK);
        }
        let settled = {
            let frame = ed.render(QUICK);
            frame.pixels.to_vec()
        };
        ed.resize(w, h);
        let full = ed.render(QUICK);
        assert_eq!(full.pixels, settled.as_slice(), "{w}x{h}: a full repaint of a settled editor changed pixels");
        ed.tick(1.0 / 60.0);
        let clean = ed.damage().is_some_and(|r| r.is_empty());
        if clean {
            let idle = ed.render(QUICK);
            assert_eq!(idle.pixels, settled.as_slice(), "{w}x{h}: a clean frame changed pixels");
        }
    }
}

/// A scale change invalidates the cached plate, so meter-only damage must still repaint the plot.
#[test]
fn scale_change_repaints_an_open_popover() {
    if in_child("scale_change_repaints_an_open_popover") {
        return;
    }
    let plugin = OpenEQ::default();
    for (w, h) in SIZES {
        let mut ed = open(&plugin, w, h);
        click(&mut ed, B_ENGINE);
        let got = ed.render(1.0).pixels.to_vec();
        ed.resize(w, h);
        let expected = ed.render(1.0);
        assert_eq!(got.as_slice(), expected.pixels, "{w}x{h}: the scale change left the plot and popover blank");
    }
}

/// The frame-time gate: every page at 1500x860, timed at 2x over 15 frames of 30 Hz live noise after
/// a warmup. A page whose median frame reaches 33 ms fails. PAGES=eq,water,... times only those pages.
#[test]
#[ignore = "frame-time gate: cargo test --release --test editor_ui frame_cost -- --ignored --nocapture"]
fn frame_cost() {
    if in_child("frame_cost") {
        return;
    }
    let only: Vec<String> = std::env::var("PAGES").unwrap_or_default().split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
    assert!(only.iter().all(|p| PAGES.contains(&p.as_str())), "PAGES names are {PAGES:?}");
    let mut seed = 1u32;
    let mut over = Vec::new();
    for page in PAGES.into_iter().filter(|p| only.is_empty() || only.iter().any(|o| o == *p)) {
        // A fresh plugin per page: the analyzer source lives in the plugin, so each page starts at POST.
        let mut plugin = five_bells(&mut seed);
        let mut ed = open(&plugin, 1500, 860);
        goto(&mut ed, page);
        for _ in 0..WARMUP {
            feed(&mut plugin, &mut seed, 1600);
            ed.tick(1.0 / 30.0);
        }
        let _ = ed.render(2.0);
        let mut ms = Vec::with_capacity(FRAMES);
        let mut dirty = 0.0;
        for _ in 0..FRAMES {
            feed(&mut plugin, &mut seed, 1600);
            let (t, share) = timed_frame(&mut ed, 2.0);
            ms.push(t);
            dirty += share;
        }
        let worst = ms.iter().copied().fold(0.0, f64::max);
        let med = median(&mut ms);
        println!("{page:>12} render(2.0) median_ms={med:.2} max_ms={worst:.2} dirty_pct={:.1}", 100.0 * dirty / FRAMES as f64);
        if med >= 33.0 {
            over.push(page);
        }
    }
    assert!(over.is_empty(), "median frame of 33 ms or more on {over:?}");
}

#[test]
fn png_encoder_writes_valid_files() {
    assert_eq!(crc32(b"IEND"), 0xae42_6082);
    assert_eq!(adler32(b"abc"), 0x024d_0127);
    let file = png(2, 2, &[0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0x00ff_ffff]);
    assert!(file.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x02\0\0\0\x02\x08\x02"));
    assert!(file.ends_with(b"\0\0\0\0IEND\xae\x42\x60\x82"));
}

/// A frame as an 8-bit RGB PNG. The zlib stream uses stored blocks, so it needs no compressor.
fn png(width: usize, height: usize, pixels: &[u32]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(height * (1 + 3 * width));
    for row in pixels.chunks(width) {
        raw.push(0); // filter: none
        for &p in row {
            raw.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8]);
        }
    }
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (i, b) in blocks.iter().enumerate() {
        z.push((i + 1 == blocks.len()) as u8);
        z.extend_from_slice(&(b.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(b.len() as u16)).to_le_bytes());
        z.extend_from_slice(b);
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in [(b"IHDR", &ihdr[..]), (b"IDAT", &z[..]), (b"IEND", &[][..])] {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }
    out
}

fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in bytes {
        a = (a + x as u32) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut c = !0u32;
    for &x in bytes {
        c ^= x as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}
