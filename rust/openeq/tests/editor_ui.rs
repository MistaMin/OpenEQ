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

use openeq::controller::is_band_used;
use openeq::editor::{theme, DynView, OpenEqEditor, Tab};
use openeq::params::{band as bk, bp, g, NUM_BANDS};
use openeq::shared::Shared;
use openeq::OpenEQ;
use openplugin::core::editor::{Key, Modifiers};
use openplugin::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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

const TABS: [Tab; 5] = [Tab::Eq, Tab::Dyn, Tab::Split, Tab::Spec, Tab::List];
const CHILD: &str = "OPENEQ_EDITOR_UI_CHILD";
/// Paint scale of a frame needed only for its hit regions, which are in points at any scale: the
/// smallest the canvas paints at.
const QUICK: f32 = 0.25;

/// In the parent: runs `test` in a child process (see the top of the file), fails if it failed,
/// and returns true. In the child: returns false, and the test runs.
fn in_child(test: &str) -> bool {
    if std::env::var_os(CHILD).is_some() {
        return false;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("editor_ui-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch settings folder");
    let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([test, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .env("OPENEQ_STORAGE", &dir)
        .output()
        .expect("run the test binary");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{test} failed:\n{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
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

#[test]
fn layout_fits_all_window_sizes() {
    if in_child("layout_fits_all_window_sizes") {
        return;
    }
    let plugin = OpenEQ::default();
    let mut ed = open(&plugin, 1500, 860);
    for (w, h) in [(1100u32, 640u32), (1500, 860), (1900, 1200)] {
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
    let mut height = None;
    for (i, t) in TABS.iter().enumerate() {
        click(&mut ed, B_TAB0 + i as i32);
        assert_eq!(ed.current_tab(), *t);
        assert!(ed.is_inspector_open(), "{t:?}");
        let h = ed.inspector_bounds().3;
        assert_eq!(*height.get_or_insert(h), h, "the inspector changes height on {t:?}");
    }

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

    // Keys: 1 to 5 pick the tabs; Space, E, I and K toggle the inspector, the engine and I/O
    // popovers and the keyboard; Escape closes the settings sheet.
    for (c, t) in ['1', '2', '3', '4', '5'].into_iter().zip(TABS) {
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

#[test]
fn popovers_toggle_and_dismiss() {
    if in_child("popovers_toggle_and_dismiss") {
        return;
    }
    let plugin = OpenEQ::default();
    let mut ed = open(&plugin, 1500, 860);
    click(&mut ed, B_ENGINE);
    assert!(ed.is_engine_open() && !ed.is_io_open());
    click(&mut ed, B_IO);
    assert!(ed.is_io_open() && !ed.is_engine_open());
    let (x, y) = empty_graph_point(&ed);
    ed.mouse_down(x, y, 1);
    ed.mouse_up(x, y);
    frame(&mut ed);
    assert!(!ed.is_io_open() && !ed.is_engine_open(), "a click on the graph at ({x}, {y}) left a popover open");
}

#[test]
fn all_three_themes_render_cleanly() {
    if in_child("all_three_themes_render_cleanly") {
        return;
    }
    let plugin = OpenEQ::default();
    let mut ed = open(&plugin, 1500, 860);
    let mut luma = [0.0f64; 3];
    for (i, l) in luma.iter_mut().enumerate() {
        theme::apply(i as i32);
        ed.tick(1.0 / 60.0);
        let f = ed.render(1.0);
        assert_eq!(f.pixels.len(), f.width * f.height);
        assert!(f.pixels.iter().any(|&p| p != f.pixels[0]), "theme {i}: the frame is one colour");
        *l = mean_luma(f.pixels);
    }
    theme::apply(0);
    assert!(luma[1] > luma[0] + 60.0 && luma[1] > luma[2] + 60.0, "Light is not clearly brighter: Graphite {:.0}, Light {:.0}, High contrast {:.0}", luma[0], luma[1], luma[2]);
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

    // Five bands: a low shelf, a dynamic bell, a split bell, a cut and a high shelf, and the
    // resonance suppressor at 45 %.
    let mut plugin = OpenEQ::default();
    for (b, (ty, hz, db)) in [(1.0, 80.0, 2.0), (0.0, 250.0, -2.5), (0.0, 1000.0, 3.5), (0.0, 3500.0, -1.5), (2.0, 10000.0, 2.0)].into_iter().enumerate() {
        for (k, v) in [(bk::TYPE, ty), (bk::FREQ, hz), (bk::GAIN, db), (bk::ACTIVE, 1.0), (bk::SHOWN, 1.0)] {
            plugin.set_param_index(bp(b, k), v);
        }
    }
    for (i, v) in [(bp(1, bk::DYN_ON), 1.0), (bp(1, bk::DYN_ABOVE_ON), 1.0), (bp(2, bk::SPLIT_ON), 1.0), (bp(2, bk::SPLIT_TRANS), 4.0), (bp(2, bk::SPLIT_TAIL), -2.0), (g::SPECTRAL_AMOUNT, 0.45)] {
        plugin.set_param_index(i, v);
    }
    plugin.prepare(48000.0, 512, 2);
    // A second of tones over quiet noise, so the spectrum, the meters and the suppressor move.
    let mut seed = 0x2545_f491u32;
    for block in 0..60 {
        let mut ch = [vec![0.0f32; 512], vec![0.0f32; 512]];
        for i in 0..512 {
            let t = (block * 512 + i) as f32 / 48000.0 * std::f32::consts::TAU;
            let tone = 0.22 * (t * 110.0).sin() + 0.16 * (t * 440.0).sin() + 0.12 * (t * 1000.0).sin() + 0.08 * (t * 3200.0).sin() + 0.05 * (t * 8000.0).sin();
            for (c, out) in ch.iter_mut().enumerate() {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                out[i] = tone * (1.0 - 0.1 * c as f32) + 0.06 * ((seed >> 8) as f32 / 16_777_216.0 - 0.5);
            }
        }
        let mut io: Vec<&mut [f32]> = ch.iter_mut().map(|c| c.as_mut_slice()).collect();
        plugin.process(&mut io, 512);
    }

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
    let mut ed = OpenEqEditor::new(EditorHost::detached());
    ed.bind(plugin.editor_state());
    ed.resize(1500, 860);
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
    ed.resize(1500, 860);
    let full = ed.render(QUICK);
    assert_eq!(full.pixels, settled.as_slice(), "a full repaint of a settled editor changed pixels");
    ed.tick(1.0 / 60.0);
    let clean = ed.damage().is_some_and(|r| r.is_empty());
    if clean {
        let idle = ed.render(QUICK);
        assert_eq!(idle.pixels, settled.as_slice(), "a clean frame changed pixels");
    }
}

/// A scale change invalidates the cached plate, so meter-only damage must still repaint the plot.
#[test]
fn scale_change_repaints_an_open_popover() {
    if in_child("scale_change_repaints_an_open_popover") {
        return;
    }
    let plugin = OpenEQ::default();
    let mut ed = open(&plugin, 1500, 860);
    click(&mut ed, B_ENGINE);
    let got = ed.render(1.0).pixels.to_vec();
    ed.resize(1500, 860);
    let expected = ed.render(1.0);
    assert_eq!(got.as_slice(), expected.pixels, "the scale change left the plot and popover blank");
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
