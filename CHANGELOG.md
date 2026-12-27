# Changelog

## Unreleased

- Built on OpenPluginSDK 25de1de. Parameters and saved sessions are unchanged.
- Fix: in the linear-phase modes the sound could drop out for a moment when two new filters came close together, mostly at the start of a VST3 render. The filter thread could overwrite the filter that was still playing.
- Fix: in a linear-phase mode, a CLAP render with Render Quality Low or Maximum lost its first sound, and the rest came at the wrong time.
- VST3: an offline render starts on the session's settings, and no unprocessed input gets into it.
- CLAP: automating the processing mode or Lookahead no longer lets unprocessed input into a render. In an offline render the host learns of the new latency only after the render, so the sound after the change stays shifted by the difference (43 ms from Zero Latency to Linear Phase at Medium quality and 48 kHz) until its end.
- Windows and Linux: a control's hover highlight and tooltip clear when the pointer leaves the editor.
- 1.0.3 (the JUCE source in `Source/`): Fix: in the linear-phase modes the sound could drop out for a moment when two new filters were ready before the next block of sound. The filter thread could overwrite the filter that was still playing.
- 1.0.3 (the JUCE source in `Source/`): Fix: a render in a linear-phase mode started with the EQ off for a moment, in the VST3 always for a different time. It now starts with the session's filter; the wait for it is limited to two seconds. Playback does not wait.
- 1.0.3 (the JUCE source in `Source/`): Fix: a render with a Render Quality other than the normal quality, or with Render Oversampling, had the wrong timing in the linear-phase modes: the CLAP lost the EQ for most of the file, the VST3 was wrong at the start. The host now learns the new latency before the render starts, and the old one again when it is over.

## 1.2.0

- OpenEQ 1.2.0 is the Rust build in `rust/openeq`. It replaces the experimental 1.1.0 packages and is the released version, with the redesigned studio UI and a GUI performance update. The C++ JUCE source in `Source/` stays at 1.0.3 Beta.
- Redesigned editor: one-row top bar (Undo/Redo, A/B, Preset, MODE, Engine, Settings, Full/Win, BYPASS, Ø and MON), slim IN/OUT meter rails, a floating inspector dock with EQ, DYN, SPLIT, RESO and LIST pages and a band strip, DSP ENGINE and MASTER I/O popovers, a settings sheet, and Graphite, Light and High Contrast themes. The DYN page has Main and Detector / SC views.
- GUI performance: the editor skips repaints of the graph, spectrum, meters and split display while nothing changes. The moving peak meters and the DYN E/T/G readouts show whole numbers; RATIO keeps one decimal (X.X:1).
- Digital+ Steps now takes effect when changed and after a session reload. The 1.0.3 fixes (repeated LV2 offline renders, linear-phase filter rebuilds in VST3 and LV2, 2x oversampling while playing, preset import/saving, undo after loading, offline render oversampling, Output Gain sidechain) are merged into the Rust build.
- Same 1,354 parameters and state format as 1.0.3. Audio Unit, VST3, CLAP, LV2 and AAX on macOS 11 or later (universal, signed and notarized `.pkg`); VST3, CLAP and LV2 on Windows (x64, unsigned installer) and Linux (x86_64, `.tar.gz`). No Standalone application.
- Known issues: the AAX has no page tables (the AAX validator's page-table test fails); Windows and Linux builds have automated tests and validators on CI and are not yet tried in a DAW host. Final 1.2.0 validator, host and hash results: the Rust crate, the macOS universal binaries and their validators, and the REAPER 7.80 CLAP host checks passed, with the signed AAX validator at 5 of 6; the full report and the host limits are in [RELEASE_NOTES.md](RELEASE_NOTES.md), and SHA-256 checksums, sizes and the manifest are on the [v1.2.0 release page](https://github.com/MistaMin/OpenEQ/releases/tag/v1.2.0).

## 1.1.0

- The first packages of the Rust build in `rust/openeq`, for testing only. The build in `Source/` stays at 1.0.3 Beta; use that one for normal work.
- Audio Unit, VST3, CLAP, LV2 and AAX on macOS 11 or later (universal); VST3, CLAP and LV2 on Windows (x64) and Linux (x86_64). No Standalone.
- Same parameters, editor layout and controls as 1.0.3.
- Known issue: Digital+ Steps does not take effect when changed.
- Ported before several of the 1.0.3 fixes below; they have not been checked in this build, and some settings sound different from 1.0.3. See the [1.1.0 release notes](https://github.com/MistaMin/OpenEQ/releases/tag/v1.1.0).

## 1.0.3 Beta

- Fix: an offline render that starts again without the host resetting the plugin (seen with LV2) no longer carries filter, dynamics or suppressor state over from the last render.
- Fix: changing Digital+ Steps while playing had no effect, and a reopened session could come up without them.
- Fix: 2x Oversampling changed by automation, A/B or a session load on a running plugin now takes effect (a short gap in the audio while it switches); before, only the editor button applied it.
- Fix: in VST3 and LV2, every mode with a linear-phase filter rebuilt that filter on almost every audio block.
- Fix: the offline render oversampling setting no longer changes the realtime 2x button, and re-prepares only when the host switches on its main thread.
- Fix: JSON import ignores "nan" and "inf" values, and refuses a file with no band settings instead of clearing the bands.
- Fix: deleted user presets no longer return from the old preset folder; a failed preset save now says so.
- Fix: undo history is cleared after loading a preset or session and after switching A/B; LV2 hosts also get the new values then.
- Adds CLAP and LV2 formats, and Windows (x64) and Linux (x86_64) builds of VST3, CLAP and LV2.
- Fix: with Output Gain away from 0 dB, the gain was also applied to the sidechain input buffer.

## 1.0.2 Beta

- The editor uses much less CPU while nothing is changing: the graph, spectrum, meters and split display repaint only when something moves (and the graph at least once a second). In the Standalone, idle with no signal, this went from about 35% of one core to about 9%. With audio playing the saving is much smaller.
- The glow on the selected band is now steady instead of pulsing.
- A change made in Settings or the theme can take up to a second to show on the graph.
- No audio or parameter changes.

## 1.0.1 Beta

- The DRIVE readout showed 1% at full drive; it now reads 0 to 100%, and typing 100 or 100% sets full drive.
- The top bar, buttons and graph labels follow the theme and read clearly in Graphite, Light and High contrast.
- Adds an AAX build for Pro Tools, installed with the new installer. No audio or parameter changes.
- Drive is gentle by design: at full drive a -20 dBFS sine comes out about 2 dB lower with mild saturation.

## 1.0 Beta

First numbered beta release (numeric version 1.0.0). Builds on the 0.3.0-beta source.

- Instance menu: the INST button lists every OpenEQ instance in this host process by its track name (with the track colour when the host gives one; "Instance N" when it gives none, and " (2)" for duplicates). Choosing one makes this window edit that instance; choosing this plug-in's own row switches back. If the edited instance is closed, the window returns to its own instance. The header badge shows the name of the instance being edited. Hosts that run each plug-in in its own process cannot show other instances.
- "Rename ..." in the instance menu gives the edited instance a name of your own. It wins over the track name, is saved with the session (not in presets or A/B slots), and helps in hosts that do not report track names. Unnamed instances read "Instance <id>", and every listed name is unique.
- The two-way parameter mirror moved to a submenu of the instance menu. Changes from host automation are now written to the other instance by the message thread; the audio thread no longer touches the other instance or tears the link down.
- Loading a damaged preset file now reports failure and changes nothing; a damaged saved default is ignored.
- The settings file is guarded by an inter-process lock, so two host processes do not overwrite each other's settings.
- Build: the measurement probes (`response_probe`, `response_compare`, `plugin_probe`) now live in `Tools/` and are built only with `-DOPENEQ_BUILD_PROBES=ON`.
- Tests: the regression suite keeps its settings and presets in a temporary folder and no longer needs an enlarged stack.
- Transient/tonal split is a two-stream engine; each band has its own gain per stream. About 37 ms of latency at 48 kHz while any band is split (Zero Latency mode only).
- Resonance suppressor on the RESO field: compares each frequency with its smoothed surroundings and removes only the excess, independent of input level. About 43 ms of latency at 48 kHz while on.
- New analyzer views: POST, PRE, SIDE, WATER, SPECTRO and SPEC 3D.
- Input Trim, shared input/output level meter with peak hold, and a grouped output section.
- Faster band processing chain, split medians, analyzer rings, meters, auto gain and convolution.
- Fixed a crash when a linked instance outlived the instance it was linked to, and a link that could be taken over by a new instance created at the same memory address.
- Fixed a crash when clicking the DYNAMICS key with the editor open.
- Selecting another band no longer switches off the previous band's dynamics settings.
- The release label now reads "1.0.1 Beta".

Known issues are listed in [RELEASE_NOTES.md](RELEASE_NOTES.md).

## 0.3.0-beta

Initial public source.
