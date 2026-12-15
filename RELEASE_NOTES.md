# OpenEQ 1.2.0

A parametric and dynamic equalizer: 32 bands, per-band routing, above/below dynamics, a transient/tonal split, a resonance suppressor, and zero-latency, linear-phase, analogue and mixed-phase processing modes. Version 1.2.0 is the Rust build in `rust/openeq`, with a redesigned studio UI and a GUI performance update. It replaces the experimental 1.1.0 packages. The legacy C++ JUCE source in `Source/` remains at 1.0.3 Beta.

Save your sessions and report reproducible problems with the host name and version, sample rate, buffer size and the steps that reproduce them.

## Formats and requirements

- macOS 11 or later, universal arm64 + x86_64: Audio Unit, VST3, CLAP, LV2 and AAX (Pro Tools) in a signed and notarized installer package `OpenEQ-1.2.0-macos.pkg`. The AAX is signed for Pro Tools.
- Windows 10 or later, x64: VST3, CLAP and LV2 in `OpenEQ-1.2.0-windows-x64-setup.exe`. It is **not code-signed**, so Windows may warn before running it.
- Linux x86_64, built on Ubuntu 22.04: VST3, CLAP and LV2 in `OpenEQ-1.2.0-linux-x86_64.tar.gz`, with `usr/lib/vst3`, `usr/lib/clap` and `usr/lib/lv2` folders and `usr/share/doc/openeq`.
- **The Standalone application is not included in 1.2.0**, as in 1.1.0 and 1.0.3 Beta. It is not shipped from either the Rust or the JUCE source for this release.

## What is in this release

- Redesigned studio editor: a single-row top bar with Undo/Redo, A/B, Preset, MODE, Engine, Settings, Full/Win, BYPASS, polarity invert (Ø) and MON; slim IN and OUT meter rails; a floating inspector dock with EQ, DYN, SPLIT, RESO and LIST pages, a band strip and a band stepper; DSP ENGINE and MASTER I/O popovers; a settings sheet; and Graphite, Light and High Contrast themes.
- GUI performance: the graph, spectrum, meters and split display repaint only when something changes or moves. The moving peak meters and the DYN E/T/G readouts now show whole numbers, while RATIO keeps one decimal (X.X:1).
- Digital+ Steps now takes effect when changed and after a session reload. The 1.0.3 fixes — repeated LV2 offline renders, VST3/LV2 linear-phase filter rebuilds, 2x Oversampling while playing, preset import and saving, undo after loading, offline render oversampling, and Output Gain applied to the sidechain buffer — are merged into the Rust build.
- Same 1,354 parameters, editor identity and state format as 1.0.3: 41 per band and 42 globals, all automatable, with presets, JSON import, A/B, undo/redo and an instance switcher that lists the instances in the same host process by track name.
- Six analyzer views (POST, PRE, SIDE, WATER, SPECTRO, SPEC 3D), a ±12/18/30 dB graph range, Grab, a piano keyboard, Input Trim, slim input and output meters with peak hold and the full filter-type families.

## Checks for this release

The final 1.2.0 QA results are below. They cover the Rust crate and DSP, the signed macOS universal binaries (arm64 + x86_64, min_os 11.0) and their validators, macOS DAW host verification, and the Windows and Linux CI builds.

### Rust crate and DSP tests (`rust/openeq`)

- `rt_lint`: 0 findings (24 audio-path functions in 40 files); `cargo clippy --all-targets -- -D warnings`: clean, 0 warnings.
- `cargo test --release`: 50 lib tests (including `text_is_whole_apart_and_readable` across all pages/themes/window sizes and `column_fill_matches_the_polygon`), 1 conformance test (`conforms`), 8 `editor_ui` tests and 3 `host_behaviour` tests.
- `soak_many_seeds` (`OPENPLUGIN_SOAK_SEEDS=200`) and `fuzz_strict` (2/2 passed in 3627.24 s) passed; `examples/golden --check`: 51/51 scenarios bit-exact to `df63bba`.
- `editor_ui::frame_cost` at 2x backing scale (1500x860 window / 3000x1720 pixels, 30 Hz live noise): median frame times 0.00–23.21 ms across all 12 views (Settings 0.00 ms, SPLIT 6.04 ms, DYN Main 6.08 ms, LIST 5.99 ms, RESO 6.20 ms, SPECTRO 6.22 ms, Engine 6.87 ms, SPEC 3D 6.92 ms, WATER 7.28 ms, I/O 16.75 ms, DYN Detector 23.16 ms, EQ 23.21 ms), all under the 33 ms budget.

### macOS universal binaries (arm64 + x86_64, min_os 11.0) and validators

- `auval -v aufx Opq1 Opeq` (Component Version: 1.2.0): AU VALIDATION SUCCEEDED.
- `pluginval` strictness 10 on VST3 (OpenEQ v1.2.0) and Audio Unit (OpenEQ v1.2.0): SUCCESS. The Audio Unit retains the pre-existing warning on disabling the non-main sidechain bus.
- `clap-validator`: 44 run, 37 passed, 0 failed, 7 skipped.
- `lv2_validate`: 0 errors across 84 files (20665 restrictions checked).
- `aax_validate.sh` on the Developer ID + PACE Eden signed `OpenEQ.aaxplugin`: 5 of 6 passed (test.describe_validation, test.parameters, test.parameter_traversal.random.fast, test.page_table.automation_list and test.load_unload); test.page_table.load fails as expected because AAX page tables are not included.

### macOS DAW host verification (REAPER 7.80)

- CLAP: OpenEQ (1.2.0 confirmed via `lsof`) passed load (1,357 parameters), finite output (-4.4 dBFS), non-silent (-14.8 dBFS), deterministic repeat render (-240.0 dB difference), editor open (1500x913, visually verified), audio and visual sweeps on the tested band and suppressor controls (Band 1 Type/Frequency/Gain/Q, Band 2 Frequency/Gain, Spectral Amount), project state save/reopen, and 5 editor close/open cycles.
- Host limits, reported honestly: REAPER Audio Unit and VST3 host sweeps were shadowed on the test machine by previously installed system 1.1.0 bundles in `/Library/Audio/Plug-Ins/`; Pro Tools AAX acceptance was not run because replacing system `/Library/` bundles needed administrator credentials not supplied in this session; dedicated LV2 host renders and long-session listening checks were not repeated separately for 1.2.0.

### Windows and Linux

- Built and verified on CI (`.github/workflows/rust-builds.yml`: `cargo test --release --locked`, `pluginval` strictness 10 on VST3, `clap-validator` and `lv2_validate` on Linux); not yet tried in a DAW host.

### Release files, sizes and hashes

- SHA-256 checksums (`.sha256`), exact archive sizes and `opengrid-manifest.json` are published alongside the signed macOS `.pkg` and the CI Windows/Linux packages on the [v1.2.0 GitHub release page](https://github.com/MistaMin/OpenEQ/releases/tag/v1.2.0). Individual hash strings are not reproduced here.

## Known issues and limits

- The AAX has no page tables: the AAX validator reports that test as failed, and control surfaces map parameters by default order. The signed-build AAX validator passes 5 of 6 tests (see Checks for this release); test.page_table.load fails as expected because AAX page tables are not included.
- Windows and Linux: built and checked with automated tests and validators on CI; not yet tried in a DAW host.
- Linear-phase modes leave dynamic and all-pass bands out and use the band gain alone for split bands. Changing FIR quality resets the overlap and may produce a discontinuity.
- Hosts that run each plug-in in its own process (or sandbox) cannot list other instances in the INST menu, and mirroring is then unavailable; where a host sends no track names, use Rename.
- MONITOR, frequency audition, detector LISTEN, the analyzer view, the graph range, the FFT display settings, Grab and the Keys strip are temporary and are not saved.
- Long-session listening checks of the newer audio paths were not repeated separately for 1.2.0.
- Full display, tooltip and behaviour limits of the redesigned editor are listed in the [user manual](docs/USER_MANUAL.md); the 1.2.0 QA results are in Checks for this release above.

## Installing

Run `OpenEQ-1.2.0-macos.pkg` and choose the formats you want. They install to `/Library/Audio/Plug-Ins/Components`, `/Library/Audio/Plug-Ins/VST3`, `/Library/Audio/Plug-Ins/CLAP`, `/Library/Audio/Plug-Ins/LV2` and `/Library/Application Support/Avid/Audio/Plug-Ins`. On Windows, run the setup executable; the formats install under `C:\Program Files\Common Files`. On Linux, unpack the archive from `/` or copy the folders to `~/.vst3`, `~/.clap` and `~/.lv2`.

## Release files

- `OpenEQ-1.2.0-macos.pkg` (and `.sha256`)
- `OpenEQ-1.2.0-windows-x64-setup.exe` (and `.sha256`)
- `OpenEQ-1.2.0-linux-x86_64.tar.gz` (and `.sha256`)
- `OpenEQ-User-Manual.pdf`
- `opengrid-manifest.json`

The `.sha256` checksums, exact archive sizes and `opengrid-manifest.json` are on the [v1.2.0 GitHub release page](https://github.com/MistaMin/OpenEQ/releases/tag/v1.2.0); hash values are not reproduced here. The release carries the manual PDF, the manifest and the checksums alongside the installers.
