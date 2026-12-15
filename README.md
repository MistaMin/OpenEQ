# OpenEQ

**A 32-band parametric, dynamic and linear-phase equalizer with a transient/tonal split and a resonance suppressor.** by OpenGrid

![OpenEQ editor](docs/images/editor.png)

| | | |
|---|---|---|
| ![EQ page](docs/images/inspector-eq.png) | ![DYN page](docs/images/inspector-dyn.png) | ![SPLIT page](docs/images/inspector-split.png) |
| ![RESO page](docs/images/inspector-reso.png) | ![WATER view](docs/images/view-water.png) | ![SPECTRO view](docs/images/view-spectrogram.png) |
| ![SPEC 3D view](docs/images/view-spec3d.png) | ![Instance menu](docs/images/instance-menu.png) | |

The large picture is the OpenEQ 1.2.0 editor: a one-row top bar, slim IN and OUT meter rails, the response graph over the analyzer, the analyzer HUD keys and the floating inspector dock. The smaller pictures show the EQ, DYN, SPLIT and RESO inspector pages, the WATER, SPECTRO and SPEC 3D analyzer views, and the INST instance menu.

## Version 1.2.0

- The Rust build in [`rust/openeq`](rust/openeq) becomes the released version, with a redesigned studio UI and a GUI performance update. The legacy C++ JUCE source in `Source/` stays at 1.0.3 Beta.
- Redesigned editor: one-row top bar (Undo/Redo, A/B, Preset, MODE, Engine, Settings, Full/Win, BYPASS, Ø and MON), slim IN/OUT meter rails, a floating inspector dock with EQ, DYN, SPLIT, RESO and LIST pages and a band strip, DSP ENGINE and MASTER I/O popovers, a settings sheet, and Graphite, Light and High Contrast themes.
- GUI performance: the editor redraws only what changes while nothing moves; the moving peak meters and the DYN E/T/G readouts show whole numbers, while RATIO keeps one decimal (X.X:1).
- Digital+ Steps and the 1.0.3 fixes (offline render state, 2x oversampling while playing, preset import and saving, undo after loading, Output Gain sidechain, linear-phase filter rebuilds) are merged into the Rust build.
- Five formats on macOS, three on Windows and Linux. **No Standalone application is included in 1.2.0.**

## Download

| Platform | Download | Formats |
|---|---|---|
| macOS 11 or later, universal arm64 + x86_64 | [OpenEQ-1.2.0-macos.pkg](https://github.com/MistaMin/OpenEQ/releases/download/v1.2.0/OpenEQ-1.2.0-macos.pkg) | Audio Unit, VST3, CLAP, LV2, AAX |
| Windows 10 or later, x64 | [OpenEQ-1.2.0-windows-x64-setup.exe](https://github.com/MistaMin/OpenEQ/releases/download/v1.2.0/OpenEQ-1.2.0-windows-x64-setup.exe) | VST3, CLAP, LV2 |
| Linux x86_64 (built on Ubuntu 22.04) | [OpenEQ-1.2.0-linux-x86_64.tar.gz](https://github.com/MistaMin/OpenEQ/releases/download/v1.2.0/OpenEQ-1.2.0-linux-x86_64.tar.gz) | VST3, CLAP, LV2 |

SHA-256 files and the manifest are on the [v1.2.0 release page](https://github.com/MistaMin/OpenEQ/releases/tag/v1.2.0). The macOS installer is signed with a Developer ID and notarized by Apple, and its AAX is signed for Pro Tools. The Windows installer is **not code-signed**, so Windows may warn before running it. On Linux, unpack the archive from `/` or copy the plug-in folders to `~/.vst3`, `~/.clap` and `~/.lv2`.

**Not in this release: the Standalone application.** It was not part of 1.1.0 or 1.0.3 Beta either. Final 1.2.0 validator, host and hash results: the Rust crate (`cargo test --release`, `rt_lint` 0 findings, clippy clean), the macOS universal binaries (`auval`, `pluginval` strictness 10 on VST3 and Audio Unit, `clap-validator`, `lv2_validate` and the signed AAX validator at 5 of 6) and REAPER 7.80 CLAP host verification passed; SHA-256 checksums, sizes and `opengrid-manifest.json` are on the [v1.2.0 release page](https://github.com/MistaMin/OpenEQ/releases/tag/v1.2.0), and the full report and host limits are in [RELEASE_NOTES.md](RELEASE_NOTES.md). The Windows and Linux builds are checked with automated tests and validators on CI and have not yet been tried in a DAW host. The AAX has no page tables (the AAX validator reports that test as failed), and control surfaces map parameters by default order.

## User guide

[User manual](docs/USER_MANUAL.md) · [Changelog](CHANGELOG.md) · [Release notes](RELEASE_NOTES.md)

## Features

- 32 bands with bell, shelf, cut, notch, band-pass, tilt, all-pass, and character filter shapes.
- Per-band stereo, left, right, mid, side, and mid/side placement, with solo and pan controls.
- Above/below dynamic EQ with configurable detection, sidechain input, relative detection, timing, and lookahead.
- Transient/tonal splitting: the audio is separated into a transient stream and a tonal stream that add back to the input, and each band has its own gain per stream. Adds about 37 ms of latency while any band is split; Zero Latency mode only.
- Resonance suppressor: turns down only what stands out from its surroundings in the spectrum, so ringing peaks are pulled back while tilt and broad tone are left alone. Independent of input level. Depth, sharpness, selectivity, attack, release, region, stereo link, mix, hard mode and a delta listen. Adds about 43 ms of latency at 48 kHz while on.
- Zero-latency, linear-phase, analogue, mixed-phase, and analogue zero-latency processing modes, with configurable FIR windows, offline render quality and Digital+ Steps.
- Interactive response graph, POST/PRE/SIDE/WATER/SPECTRO/SPEC 3D analyzer views, a ±12/18/30 dB graph range, spectrum grab, a piano keyboard, and an FFT menu.
- A movable, collapsible inspector dock with EQ, DYN, SPLIT, RESO and LIST pages, a band strip and a band stepper.
- DSP ENGINE and MASTER I/O popovers hold the processing, FIR, offline render, level, stereo and colour controls.
- Presets, JSON preset import, theme files, Graphite/Light/High Contrast themes, undo/redo, A/B comparison, and an instance switcher that lists the other OpenEQ instances in the same host process by track name and edits any of them from one window.
- Output gain, width, balance, side trim, drive, oversampling, and host automation/state restoration.

## Known issues

Known issues for this release and the full 1.2.0 QA results (macOS validators, REAPER 7.80 CLAP host checks, the signed AAX validator at 5 of 6, the CI builds and the reported host limits) are listed in [RELEASE_NOTES.md](RELEASE_NOTES.md); the changelog is in [CHANGELOG.md](CHANGELOG.md). Save your sessions and report reproducible problems with the host version, sample rate, buffer size, and reproduction steps.

Linear-phase processing omits dynamic and all-pass band contributions and uses the band gain alone for split bands. Changing FIR quality resets the overlap and may produce a discontinuity. Hosts that isolate plug-ins into separate processes cannot share the cross-instance registry. See [feature coverage](docs/FEATURE_COVERAGE.md) and [filter validation notes](docs/FILTER_VALIDATION.md) for engineering details and remaining checks.

## Building

**OpenEQ 1.2.0 (`rust/openeq`):** requires a Rust toolchain (edition 2024) and a checkout of OpenPluginSDK at the revision pinned in `rust/openeq/Cargo.toml` (`OPENPLUGIN_SDK`), plus the VST3 and Audio Unit SDKs for those shells.

```sh
cd rust/openeq
cargo test --release --locked
scripts/build.sh                 # macOS bundles in rust/openeq/dist/
```

`scripts/build.sh` builds VST3, Audio Unit, CLAP and LV2 by default, and AAX when an AAX SDK is found (set `OE_FORMATS` and `OE_ARCHS` to narrow it). Windows and Linux release builds run from [`.github/workflows/rust-builds.yml`](.github/workflows/rust-builds.yml), producing the unsigned `setup.exe` and the `.tar.gz`. `cargo tree --manifest-path rust/openeq/Cargo.toml -e normal` lists the third-party crates.

**Legacy 1.0.3 Beta (`Source/`):** requires CMake 3.22+ and a C++20 compiler. CMake fetches JUCE 8.0.6 automatically.

```sh
cmake -B build -DCMAKE_BUILD_TYPE=Release
cmake --build build --config Release -j
ctest --test-dir build --output-on-failure
```

Build outputs are in `build/OpenEQ_artefacts/Release/{VST3,AU,CLAP,LV2,Standalone}/` (AU on macOS only). Plugin copying after build is on by default; `-DOPENEQ_COPY_PLUGINS=OFF` turns it off. Windows and Linux builds of the legacy source run from `.github/workflows/native-builds.yml`. The measurement tools `response_probe`, `response_compare` and `plugin_probe` (sources in `Tools/`) are not built by default; configure with `-DOPENEQ_BUILD_PROBES=ON` to build them, and `response_probe` requires an explicit `--plugin <VST3 path>` argument. The regression suite keeps its settings and presets in a temporary folder.

`python3 Tools/build_user_manual.py` builds `output/pdf/OpenEQ-User-Manual.pdf` from `docs/USER_MANUAL.md` (reportlab and Pillow required); run with `--self-test` to check the parser.

## Repository layout

`rust/openeq/` the 1.2.0 Rust plug-in and its build scripts, `Source/` the legacy 1.0.3 Beta C++ JUCE plug-in, `Source/UI/` legacy controls, `Tests/` regression tests, `Tools/` measurement tools and the manual builder, `docs/` manual, engineering notes and screenshots, `third_party/` GoodLookinUI.

## License

OpenEQ's own source code is available under the [MIT License](LICENSE), copyright Marcos Quirino Deida. The official binaries are freeware under [BINARY_LICENSE.txt](BINARY_LICENSE.txt). The 1.2.0 binaries are built on OpenPluginSDK, GoodLookin DRI and the Rust crates listed in [rust/openeq/THIRD_PARTY_LICENSES.md](rust/openeq/THIRD_PARTY_LICENSES.md); the legacy 1.0.3 Beta source uses JUCE 8.0.6 (AGPLv3 or a commercial JUCE licence) and GoodLookinUI (MIT). OpenGrid builds its released legacy binaries under its commercial JUCE licence; anyone building that source from scratch must comply with the JUCE licence that applies to them. See [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) for the full list.

VST is a trademark of Steinberg Media Technologies GmbH. Audio Units is a trademark of Apple Inc. AAX and Pro Tools are trademarks of Avid Technology, Inc. macOS is a trademark of Apple Inc. Other format names are used only to describe compatibility.
