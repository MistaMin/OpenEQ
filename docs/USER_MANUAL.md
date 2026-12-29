# OpenEQ User Manual

OpenEQ 1.2.0, by OpenGrid. A parametric and dynamic equalizer with 32 bands, per-band stereo placement, above/below dynamics, a transient/tonal split, a resonance suppressor, harmonics for each band and for the main output, and zero-latency, linear-phase, analogue and mixed-phase processing modes.

This manual describes the 1.2.0 build: the Rust build in `rust/openeq`, with the redesigned studio editor. Every name, range and default below is taken from that build's source (the parameters in `rust/openeq/src/params.rs`, the editor in `rust/openeq/src/editor/` and the settings in `rust/openeq/src/settings.rs`); the legacy C++ JUCE source in `Source/` stays at 1.0.3 Beta. The harmonics (the HARM page and the four harmonic knobs of the COLOUR card) are newer than the 1.2.0 packages. Final 1.2.0 validator, host and hash results: the Rust crate and DSP tests, the macOS universal binaries and their validators, and the REAPER 7.80 CLAP host checks passed (the signed AAX validator passed 5 of 6 tests); the Windows and Linux CI builds were verified but not yet run in a DAW host. SHA-256 checksums, exact archive sizes and `opengrid-manifest.json` are on the v1.2.0 GitHub release page at `https://github.com/MistaMin/OpenEQ/releases/tag/v1.2.0`; the host limits found by QA are in Known issues. Save your sessions often and read Known issues before you rely on it.

![OpenEQ main window](images/editor.png)

## Contents

- Installing and formats
- The window at a glance
- The top bar
- The DSP ENGINE popover
- The MASTER I/O popover
- Processing modes, latency and linear phase
- The graph: bands, mouse and keys
- Analyzer views and display controls
- The input and output meter rails
- The floating inspector dock: EQ, DYN, SPLIT, RESO, LIST and HARM
- Instances: the INST menu, switching, renaming and mirroring
- Presets and JSON import
- Settings
- Hotkeys
- Parameter reference: 45 per-band parameters, 46 global parameters
- Host notes
- Known issues
- Licence and trademarks

## Installing and formats

OpenEQ 1.2.0 ships for macOS, Windows and Linux. On macOS it comes as a signed and notarized installer package, `OpenEQ-1.2.0-macos.pkg`, with universal (arm64 and x86_64) plug-ins for macOS 11 or later in five formats:

| Format | Installed to |
|---|---|
| Audio Unit (AU) | `/Library/Audio/Plug-Ins/Components/OpenEQ.component` |
| VST3 | `/Library/Audio/Plug-Ins/VST3/OpenEQ.vst3` |
| CLAP | `/Library/Audio/Plug-Ins/CLAP/OpenEQ.clap` |
| LV2 | `/Library/Audio/Plug-Ins/LV2/OpenEQ.lv2` |
| AAX (Pro Tools) | `/Library/Application Support/Avid/Audio/Plug-Ins/OpenEQ.aaxplugin` |

Run the installer and choose the formats you want. **There is no Standalone application in this release.**

**Windows** (10 or later, x64): run `OpenEQ-1.2.0-windows-x64-setup.exe`. It is not code-signed, so Windows may warn before running it. The formats install to `C:\Program Files\Common Files\VST3\OpenEQ.vst3`, `C:\Program Files\Common Files\CLAP\OpenEQ.clap` and `C:\Program Files\Common Files\LV2\OpenEQ.lv2`.

**Linux** (x86_64): `OpenEQ-1.2.0-linux-x86_64.tar.gz` holds `usr/lib/vst3`, `usr/lib/clap` and `usr/lib/lv2` (and documentation in `usr/share/doc/openeq`). Unpack it from `/`, or copy the folders to `~/.vst3`, `~/.clap` and `~/.lv2`.

The Windows and Linux builds are checked with automated tests and validators on CI and have not yet been tried in a DAW host. Final 1.2.0 validator, host and hash results: the macOS validators (`auval`, `pluginval` strictness 10, `clap-validator`, `lv2_validate`) and the REAPER 7.80 CLAP host checks passed, with the signed AAX validator at 5 of 6; SHA-256 checksums, sizes and `opengrid-manifest.json` are on the v1.2.0 GitHub release page.

OpenEQ has a stereo main input and output and an optional stereo (or mono) sidechain input named "Sidechain". The sidechain feeds the External detector and relative sources of the dynamics, the SC switch of the resonance suppressor, and the SIDE analyzer view.

## The window at a glance

- **One-row top bar:** the OpenEQ title and the `1.2.0` version label, a track-colour swatch and the instance badge (INST); then Undo / Redo, A / B, Preset, MODE and the Engine key; then Settings, Full (Win when full), BYPASS, Ø (polarity invert) and MON.
- **Slim IN rail (left):** the input meter and a TRIM value pill. **Slim OUT rail (right):** the output meter, an OUT value pill and the I/O key.
- **Centre:** the graph with the analyzer behind it. A HUD strip at its top right holds the analyzer view button, the graph range button, FFT, Grab and Keys. A notice line at the top left of the graph explains anything temporary or restricted (see below). A piano keyboard runs along the bottom of the graph when Keys is on.
- **Floating inspector dock:** a movable panel over the graph. It has a band strip, a header and one body page: EQ, DYN, SPLIT, RESO, LIST or HARM.
- **Popovers and sheet:** the DSP ENGINE popover (Engine key, or E), the MASTER I/O popover (I/O key, or I), and the modal Settings sheet (Settings key).

The default window is 1500 x 860 pixels at 100% GUI scale. It can be resized from 1100 x 640 to 1900 x 1200 (both multiplied by the GUI scale). Full fills the display and the key then reads Win to return to the previous size; some hosts do not allow plug-in windows to resize. The open inspector dock is one constant height (236 points), so switching pages never moves the graph.

The notice line can show: "Linear-phase modes leave dynamic bands out", "Linear phase leaves all-pass bands out", "Monitor is temporary and is not saved", "Frequency audition is temporary and is not saved", "Detector listen is temporary and is not saved", "Resonance suppressor is on and adds latency", and "Split needs Zero Latency mode. The linear-phase modes use the band gain alone".

## The top bar

| Control | What it does | Saved |
|---|---|---|
| INST (instance badge) | Shows the name of the instance this window edits, or `EDITING name` when editing another. Opens the instance menu; see Instances. | Rename is saved with the session |
| Undo / Redo | Undo or redo the last edit made in the graph, the band list, the band menu, the keyboard, a factory preset or a band operation. Keys: Command+Z, Command+Shift+Z or Command+Y. | No |
| A / B | Two complete settings slots. Click the slot you want to hear; the lit button is the one playing. Both slots are saved with the session. | Yes |
| Preset | Opens the preset menu; see Presets. | - |
| MODE | Processing mode: Zero Latency, Linear Phase, Analog, Mix or Analog ZL. | Yes |
| Engine | Opens the DSP ENGINE popover. A dot shows when 2x OVERSAMPLE or 117-BIT is on. Key: E. | - |
| Settings | Opens the global settings sheet. | Global |
| Full / Win | Fills the display or returns to the previous size. | No |
| BYPASS | Bypasses the whole plug-in. | Yes (parameter `bypass`) |
| Ø | Inverts the polarity of the processed output. Bypass is unchanged. | Yes (parameter `polarity`) |
| MON LR, L, R, M, S | Each click cycles the output through stereo, left only, right only, mid, side. It changes what you hear and the analyzer channel. Temporary, not saved; it resets when the last editor window on that instance closes. | No |

Undo history covers edits made through OpenEQ's own editing actions. Turning a knob or a switch in the inspector, the popovers or the output rail is not recorded in the undo history, and host automation is never undone by OpenEQ. Loading a preset file is not undoable; a factory preset is.

### Presets

The Preset menu has:

- **Init**, **Tilt**, **Presence**: factory presets. Init sets every parameter to its default (bands 1 to 3 on, flat). Tilt adds a Tilt Shelf on band 1 at 800 Hz, +4 dB. Presence adds a Bell on band 1 at 3.5 kHz, +3 dB, Q 0.8. Each starts from Init.
- **User Presets**: the `.opeq` files (and older `.godeq` files) in the OpenEQ Presets folder (macOS: `~/Library/OpenEQ/Presets`, Windows: `%APPDATA%\OpenEQ\Presets`, Linux: `~/.config/OpenEQ/Presets`).
- **Save Preset...**: saves the current settings as an `.opeq` file in that folder, under a name you type.
- **Load Preset...**: loads an `.opeq` or `.godeq` file. A damaged or foreign file reports failure and changes nothing.
- **Import JSON Preset...**: imports a preset stored as JSON with normalised (0 to 1) values, with keys naming band or global parameters. A message lists how many bands were imported and any settings that could not be mapped.
- **Save as Default**: saves the current settings as `default.opeq` in the OpenEQ folder (macOS: `~/Library/OpenEQ`). New instances start from it.
- **Reset to Default**: sets every parameter to its built-in default (the same as Init). It does not load the file saved by Save as Default.

A preset holds the parameters. The instance name and the A/B slot contents of the session are not part of a preset. Global settings are stored per user, not in a session: on macOS in `~/Library/Application Support/OpenEQ/OpenEQ.xml`, on Windows in `%APPDATA%\OpenEQ\OpenEQ.xml`, on Linux in `~/.config/OpenEQ/OpenEQ.xml`.

## The DSP ENGINE popover

The Engine key in the top bar (or E) opens the DSP ENGINE popover. It holds the processing, FIR and offline render settings in three cards. Click outside it, press Escape, or press E again to close it.

- **PRECISION & RATE:** 117-BIT (double-double precision filter state; costs more CPU) and 2x OVERSAMPLE (runs the processing at twice the host rate and reports the extra latency). Both are saved with the session.
- **PHASE & LINEAR PHASE:** QUALITY (linear-phase FIR length), MIX XOVER (the frequency where minimum phase hands over to linear phase in Mix mode) and DIGITAL+ (phase-compensating all-pass steps for the Zero Latency filters).
- **FIR WINDOW & OFFLINE RENDER:** WINDOW (the FIR window shape), PADDING (impulse padding), OFFLINE Q (render quality for offline bounces), OFFLINE OS (render oversampling for offline bounces), and a TIGHTNESS knob (0 to 100%; window tightness of the FIR, the Kaiser beta or skirt).

The FFT menu holds only the analyzer display settings in 1.2.0; the FIR and offline render settings live here.

## The MASTER I/O popover

The I/O key on the OUT rail (or I) opens the MASTER I/O popover. The key is lit while any of its controls is away from its default. Three cards:

| Card | Controls |
|---|---|
| LEVEL | AUTO GAIN (on/off), TRIM (-24 to +24 dB), OUTPUT (-24 to +24 dB), SCALE (-200% to +200%) |
| STEREO | WIDTH (0% to 200%), PAN (L100 to R100), SIDE (-100 to +12 dB; the bottom reads -inf and is silence) |
| COLOUR | DRIVE (0 to 100%, a soft odd-tanh colour run at 2x; 0 is off and adds no latency), then 2ND, 3RD, 4TH and 5TH (0 to 100%, harmonics of the main output; all at 0 is off and adds no latency) |

**Harmonics of the main output:** 2ND, 3RD, 4TH and 5TH each set the amount of one harmonic added to the whole signal. The signal itself changes a little too: 3RD and 5TH lower quiet signals (3RD at 100% by 6 dB), and any amount above 0 rounds off peaks near and above 0 dBFS. They come right after DRIVE and before the resonance suppressor, and they work with DRIVE at 0 too. To add harmonics to one frequency range only, use the band's HARM page.

The TRIM pill on the IN rail and the OUT pill on the OUT rail are shortcuts to the two main gains. Every knob: drag up or down to change it, use the mouse wheel, double-click to reset (or to type a value, as set in Settings), or click with the reset modifier (Command by default) to reset. The fine-tune modifier (Shift by default) gives a tenth of the speed. The moving IN and OUT meter readouts show the highest peak since they were last cleared as a whole number of dB; click the readout or the rail header to clear it (the OUT readout turns red and reads CLIP after an overload).

## Processing modes, latency and linear phase

MODE (top bar) has five choices. The default is **Zero Latency**.

| MODE | What it does | Latency |
|---|---|---|
| Zero Latency | Minimum-phase filters (biquads). The only mode that runs dynamic bands, all-pass bands and the transient/tonal split. Digital+ and 117-BIT apply here. | 0 |
| Linear Phase | One linear-phase FIR kernel built from the band curve. | half the kernel |
| Analog | Linear-phase kernel with the magnitude of the analogue prototype (no high-frequency cramping). | half the kernel |
| Mix | Minimum phase below XOVER, linear phase above it. XOVER: 500 Hz, 1 kHz (default), 2 kHz, 4 kHz, 8 kHz. | half the kernel |
| Analog ZL | The analogue prototype rendered as a causal minimum-phase kernel. | 0 |

QUALITY (DSP ENGINE popover) sets the kernel size for every mode except Zero Latency: Low 2048, Medium 4096 (default), High 8192, Maximum 16384 samples. The linear-phase delay is half the kernel: 1024, 2048, 4096 or 8192 samples (about 21, 43, 85 or 171 ms at 48 kHz; half that at 96 kHz).

In every kernel mode (all modes except Zero Latency):

- Dynamic bands and all-pass bands are left out; the notice line says so.
- Split bands use the band gain alone; the transient and tonal gains do nothing.
- Each band's PHASE control works: 0 is linear phase, +1 minimum phase, -1 inverse phase for that band.

Other sources of latency, added together and reported to the host:

| Source | Latency |
|---|---|
| Any band split (Zero Latency mode) | 1791 samples, about 37 ms at 48 kHz |
| Resonance suppressor on (DEPTH above 0%) | 2047 samples at rates up to 50 kHz (about 43 ms at 48 kHz); 4095 up to 100 kHz; 8191 above |
| Lookahead (GLB on, or any dynamic band with AHEAD above 0) | a fixed 20 ms, whatever the time set |
| DRIVE above 0 | the delay of its internal 2x oversampler (small) |
| Harmonics: any amount above 0, on a band or on the main output | 55 samples for the bands together, and 55 for the main output |
| 2x OVERSAMPLE | the oversampler's delay; the other delays then count at the doubled rate |

When the latency changes, OpenEQ fades the output down, switches, stays silent for the new delay and fades back in, so a mode change while playing gives a short gap. Hosts that compensate plug-in delay re-align automatically; some only do so when playback restarts.

The DSP ENGINE popover also holds the settings of the FIR kernels and offline rendering:

- **Window shape (FIR):** Blackman-Harris (default), Kaiser, Hann, Hamming, Blackman, Rectangular.
- **Window tightness:** 0 to 100% (0, None, is the default). Sets the window's tightening parameter (the Kaiser beta or skirt).
- **Render quality (offline):** Realtime (default: use QUALITY), Low, Medium, High, Maximum. Used only while the host renders offline.
- **Render oversampling (offline):** Realtime (default: use the 2x OVERSAMPLE switch), Off, 2x. Offline only.
- **Impulse padding:** Short, Normal (default), Full. How much of the windowed impulse is kept.
- **Digital+ steps (IIR phase):** Off (default), 1, 2, 3, 4. Phase-compensating all-pass steps for the Zero Latency filters; in 1.2.0 they take effect when changed and after a session reload.

## The graph: bands, mouse and keys

The graph shows the summed EQ curve over the analyzer, from 20 Hz to 20 kHz. Each used band has a node in its stereo-placement colour. A dynamic band shows a second ring at its current dynamic gain and a readout of E (detected level), T (threshold), R (range) and G (gain change) in whole-number dB. A split band shows two extra nodes: green for the transient stream, blue for the tonal stream. A band with harmonics has a small amber dot at the upper left of its node. While a split band is audible, TRANSIENT and TONAL keys at the top right of the graph solo either stream. When an all-pass band is in use a PHASE trace shows its phase response.

32 band slots exist. A band is "used" while it is on or shown in the graph. A new instance starts with bands 1, 2 and 3 on at 0 dB.

Mouse:

- **Double-click empty space:** creates a band in the first free slot at that frequency and gain. Its stereo mode follows the "New band stereo mode" setting.
- **Double-click a node:** type a frequency and gain, for example `2.5k -3` or `800 Hz 4 dB`.
- **Drag a node:** frequency and gain. Shift drags at about 15% of the speed. With several bands selected, all move together.
- **Shift+click:** adds a node to the selection. Every selected node has a ring.
- **Mouse wheel over a node:** changes Q (bands that use Q). The direction follows the wheel settings.
- **Alt+click and hold a node:** auditions the band while held: you hear a band-pass at its frequency (for a high or low pass, the part it removes).
- **Alt+wheel over empty space:** tilts the analyzer display, -12 to +12 dB per octave around the pivot set in Settings. Display only, not saved; the FFT menu offers "Reset Display Tilt" while a tilt is active.
- **Right-click a node:** the band menu.
- **Ctrl or Command + right-click a node:** removes the band (can be turned off in Settings).
- **Double right-click empty space:** arms or disarms spectrum grab (can be turned off in Settings).
- **Drag a green or blue node:** changes the transient or tonal gain of a split band. Right-click or double-click it to reset it to 0 dB.

Floating controller: around the selected node small handles appear (set in Settings: All, Monitor only, or Off). Drag the **Q** handle up or down to change Q (an octave per 60 pixels, Shift for finer). Drag the **slope** handle to change the slope (the full range over 300 pixels). Hold the **monitor** handle to audition the band. An optional **remove** handle deletes the band.

Command-key edits (available anywhere in the window): Command+C copies the selected band, Command+V pastes it (over the selected band or into a free slot), Command+D duplicates it, Delete or Backspace removes the selected bands, Command+Z undo, Command+Shift+Z or Command+Y redo. The rest of the window's keys are in Hotkeys.

Band menu (right-click a node, a band-strip pill or a LIST card): Favourites (if set), Types (grouped by family), Stereo, Enable/Disable, Enable/Disable Dynamic, Invert Gain, Split to Opposite Channel, Copy, Copy In Place, Cut, Remove, Paste, Paste Inverted, Sort by Frequency, Sort by Type, Clear All Bands.

Keys button in the HUD (or K): shows or hides the piano keyboard under the graph (hidden by default). Clicking or dragging a key sets the selected band's frequency to that note (A4 = 440 Hz, notes from E0 to D#10).

Grab button in the HUD: freezes the analyzer and arms spectrum grab. Then drag on empty graph space: OpenEQ finds the nearest spectrum peak and, on release, places a Bell there (Q 2) with the gain you dragged to. The frozen trace is not saved.

## Analyzer views and display controls

The view button at the top right of the graph (the HUD) shows the current view and opens a menu: Post, Pre, Sidechain, Waterfall, Spectrogram, 3D Spectrogram. The wheel over the button steps through them. None is saved.

| View | Shows |
|---|---|
| POST | The spectrum after OpenEQ (default). |
| PRE | The spectrum before the EQ (after Input Trim). |
| SIDE | The spectrum of the sidechain input. |
| WATER | A 3D waterfall of recent spectra, newest at the front (about 2.7 s). |
| SPECTRO | A spectrogram, newest row at the top (about 8 s at 30 Hz refresh). |
| SPEC 3D | A 3D spectrogram terrain. |

![Waterfall view](images/view-water.png)

![Spectrogram view](images/view-spectrogram.png)

![3D spectrogram view](images/view-spec3d.png)

While the resonance suppressor is on, the analyzer also shows how much it is cutting across the spectrum.

Display controls, global to all instances and not saved:

- **Range button:** graph scale of ±12, ±18 or ±30 dB (default ±30 dB).
- **FFT menu, Resolution:** Every bin (default), Pairs of bins, Groups of four, Groups of eight.
- **FFT menu, Speed:** Fast, Medium (default), Slow.
- **FFT menu, Range:** analyzer floor 60, 90 (default) or 120 dB below 0 dBFS.
- **FFT menu, Reset Display Tilt:** returns the analyzer tilt to zero (shown only while the tilt is active).
- **Settings:** Analyzer refresh 15, 30 (default) or 60 Hz; analyzer tilt pivot.

## The input and output meter rails

Both slim rails have the same stereo meter: two bars (peak and RMS) with a peak-hold line that holds for about 1.5 s, a scale from +6 dB at the top to -60 dB at the bottom, and a readout on top with the highest peak since it was last cleared, shown as a whole number of dB. Click the readout or the rail header to clear it. The OUT readout turns red after an overload (and reads CLIP if the number alone would not show it). The IN meter reads the host signal before TRIM, so an overload is visible even when trimming down.

The IN rail ends in a TRIM pill and the OUT rail in an OUT pill, both opening a value or a typed entry; the OUT rail also holds the I/O key for the full MASTER I/O popover.

| Group | Control | Range | Default |
|---|---|---|---|
| IN rail / LEVEL | TRIM: input trim before the EQ and the analyzer | -24 to +24 dB, 1 dB steps | 0 dB |
| LEVEL | OUTPUT: master output gain | -24 to +24 dB | 0 dB |
| LEVEL | AUTO GAIN: auto gain, keeps a similar level after broad boosts or cuts | on/off | off |
| LEVEL | SCALE: scales every band gain; negative values invert them | -200% to +200% | 100% |
| STEREO | WIDTH: 0% mono, 100% unchanged, 200% wide | 0% to 200% | 100% |
| STEREO | PAN: output balance | L100 to R100 | C |
| STEREO | SIDE: level of the side signal; the bottom of the range (shown "-inf") is silence | -100 to +12 dB | 0 dB |
| COLOUR | DRIVE: soft saturation (odd tanh, run at 2x). 0 is off and adds no latency | 0 to 100% | 0% |
| COLOUR | 2ND, 3RD, 4TH, 5TH: harmonics of the main output, after DRIVE. All at 0 is off and adds no latency | 0 to 100% each | 0% |

## The floating inspector dock: EQ, DYN, SPLIT, RESO, LIST and HARM

The inspector dock floats over the graph, at the bottom centre by default. Drag its header to move it; click the header or its chevron to open or close it. Closed, it is a slim bar that still shows the band stepper, the six page tabs and a one-line readout. Its band strip holds one chip per used band (click to select, right-click for the band menu, scroll when there are many) and a **+** key that adds a band. When open, the header also has **On**, **Solo** and **×** (remove the selected band) keys.

The six pages are selected by the tabs or by keys 1 to 6:

- **EQ:** the selected band's filter and routing. Readout: frequency, gain, Q and type.
- **DYN:** the selected band's dynamics. Readout: E, T and G in whole-number dB (envelope or detected level, threshold, gain change). A dot on the tab shows when the band is dynamic.
- **SPLIT:** the global transient/tonal engine and the selected band's split. Readout: TRANSIENT and TONAL gains. A dot shows when the band is split.
- **RESO:** the resonance suppressor. Readout: DEPTH and SHARP, or SUPPRESSOR OFF. A dot shows when the suppressor is on.
- **LIST:** every used band as a card.
- **HARM:** the selected band's harmonics. Readout: the four amounts. A dot shows when any of them is above 0.

![Inspector, EQ page](images/inspector-eq.png)

### EQ page

Two cards:

- **FILTER & ROUTING:** TYPE (a choice menu, grouped by family), STEREO (Stereo, Mid, Side, Left, Right, Mid Side), and the quick keys DYN and SPLIT. DYN makes the band dynamic and opens the DYN page; if neither dynamics panel is on, DYN turns on Above. DYN is available only for types that have a gain. Choosing a cut whose slope is 0 sets it to 12 dB/oct. The card's caption shows the stereo placement.
- **EQUALIZER:** one row of knobs: FREQ, GAIN, Q, SLOPE (reads ATTEN for the VT LS type), PAN and PHASE. A knob is dimmed when the band type does not use it: shelves and some modelled types ignore Q; cuts, notch, band pass and all-pass have no gain; PAN works only in Stereo (left/right balance) and Mid Side (how much reaches mid and side); PHASE works only in the kernel modes.

Filter types, in the order of the TYPE menu:

- Top level: Bell, Low Shelf, High Shelf, High Pass, Low Pass, Notch, Band Pass, Tilt Shelf, Flat Tilt, Flat Top, Sword.
- Type E: E HP, E LP, E LS, E HS, E LMF, E HMF, E Low Bell, E High Bell.
- Type G: G LMF, G LS, G HS, G HP, G LP.
- British N: BritN HP, BritN LS, BritN Bell, BritN HS.
- EQ 250: 250 Bell, 250 LS, 250 HS.
- Vintage Tube: VT HP, VT LP, VT LS, VT Boost, VT Atten, VT LMF, VT HMF.
- Tone Stack: Tone Low, Tone High.
- Blue: Blue Low, Blue High.
- Misc: Allpass L, Brickwall HP, Brickwall LP, Allpass H.
- OpenEQ Extras: Soft Bell, Narrow Resonance.

The family types are OpenEQ's own circuit-style curves; some have fixed internal values, so Q or slope may do nothing for them.

![Inspector, DYN page](images/inspector-dyn.png)

### DYN page

A dynamic band moves its gain with the level of a detector signal. The page has a **DYNAMICS** switch, two views (**Main** and **Detector / SC**, the latter marked with a bullet when its detector holds anything other than its defaults) and a live readout of Env, Thr and GR in whole-number dB, or "Dynamics bypassed". The controls are live only when the band is on, dynamic, and of a type with a gain. The moving E/T/G readouts show whole numbers; the RATIO knobs keep one decimal (X.X:1).

Main view, four cards:

- **THRESHOLD:** THRESH (shared by Below and Above), KNEE (soft knee width; 0 is a hard threshold), ONSETS (transient weight: higher follows attacks faster).
- **BELOW (ON):** RANGE (largest gain change below the threshold; the sign sets the direction) and RATIO.
- **ABOVE (ON):** RANGE and RATIO.
- **TIMING:** AUTO (automatic timing and threshold: 8 ms attack, 140 ms release, threshold 8 dB above the broadband level), GLB (global lookahead: the audio runs 20 ms late and every dynamic band detects ahead by GLB MS), ATTACK, RELEASE, AHEAD (this band's lookahead; any amount above 0 adds a fixed 20 ms of latency) and GLB MS.

RATIO is a percentage. The gain change is the level's distance from the threshold multiplied by RATIO, limited by RANGE. The readout shows it as a ratio with one decimal: 0% is 1:1 (no change), 50% is 2.0:1, 75% is 4.0:1, 100% is inf:1. Values above 100% change the gain by more than the level moved.

Detector / SC view, two cards:

- **DETECTOR FILTER:** Source (Follow the band's stereo placement, Left, Right, Mid, Side, or External sidechain), LINK (detector follows the band's frequency and Q; turn off to use the detector FREQ and Q), LISTEN (hear the detector band-pass; temporary, not saved), FREQ, Q.
- **RELATIVE EQ:** Source (Energy, Left, Right, Mid, Side, External), FREE (compare against a band-pass at the relative FREQ and Q instead of the whole signal), REL (0% compares against nothing; 100% uses only the level relative to the reference), FREQ, Q.

![Inspector, SPLIT page](images/inspector-split.png)

### SPLIT page

The split engine divides the audio into a transient stream and a tonal stream. A split band applies its curve to both streams, each with its own extra gain. Split works only in Zero Latency mode and adds about 37 ms of latency at 48 kHz while any band is split.

- **BAND n SPLIT (left):** ON, TRANSIENT and TONAL (each added to the band gain; the green and blue nodes in the graph), and PHASE (the same control as in the EQ page).
- **GLOBAL SPLIT ENGINE (right):** SOURCE (material preset that scales the separation decision: Full Mix, Drums, Percussive, Instrument, Vocal), SOLO T and SOLO S (hear only the transient or the tonal stream; one at a time), SEPARATION (how much counts as transient), DECAY (how long a region stays transient), SMOOTH (slows the transient/tonal decision), and the **SPLIT BALANCE** meter (TRANS, TONAL and RATIO).

![Inspector, RESO page](images/inspector-reso.png)

### RESO page (resonance suppressor)

The suppressor finds narrow resonances and turns them down while they ring. Its header reads "RESONANCE SUPPRESSOR", a GLOBAL badge, and a status of "ON • adds latency" or "OFF • raise Depth"; it is off while DEPTH is 0%. Four switches sit in the top row: DELTA (hear only what is being removed), HARD (no ceiling on the cut; off, cuts level out at a ceiling set by DEPTH), SC (follow the external sidechain: cut here what stands out there) and M/S (detect and cut in mid and side). Three cards hold the knobs:

- **SUPPRESS:** DEPTH, SHARP (low makes broad gentle cuts, high narrow deep ones), SELECT (how far a peak must stand out before it is touched).
- **ENVELOPE & REGION:** ATTACK (1 ms to 500 ms), RELEASE (20 ms to 2 s), FLOOR (quieter frequencies are left alone), FREQ and WIDTH (centre and width of the processed region; WIDTH 10 reads ALL).
- **MIX & BAND n:** LINK (0% treats left and right separately, 100% gives both the deeper cut), MIX (dry/wet), and **FOCUS Bn** for the selected band (above 0 the suppressor works harder around that band's frequency, with a width from its Q; below 0 it works lighter; the band must be on, its gain may stay at 0).

### LIST page

The LIST page shows one card per used band: band number and filter type, a power dot that switches it on or off, and rows for F (frequency), G (gain), Q and S (slope), with D, S and H tags when the band is dynamic, split or has harmonics and a stereo badge (M, S, L, R, MS). Click a card to select the band, double-click it to edit it in the EQ page, drag cards to reorder (swap) bands, double-click empty space to add a band, right-click for the band menu, and use the wheel to scroll.

![Inspector, HARM page](images/inspector-harm.png)

### HARM page (band harmonics)

The four knobs add harmonics made from the part of the sound the selected band affects: **2ND**, **3RD**, **4TH** and **5TH**, each from 0 to 100%. All four at 0 is off: the band sounds exactly as it does without them.

- **What feeds them:** the signal after the whole EQ, before WIDTH, PAN and OUTPUT. A boost therefore drives the harmonics harder and a cut drives them less, and the work of dynamics and split is included.
- **What is added:** the new harmonics, on top of the EQ's output. At high amounts and levels the band's own tone moves a little as well: by up to about 1.4 dB for one band, and more when several bands with harmonics share a frequency. They land above the band's range and are not filtered back into it.
- **Near full scale:** a band's harmonics grow with the level in its range up to about -3 dBFS. Near and above 0 dBFS they stop growing with it, and the louder the sound gets, the more they fade next to it.
- **DC:** what the harmonics add has its DC offset removed, for bands and for the main output. An offset already in the sound stays as it is.
- **Placement:** the band's stereo mode, PAN, On and Solo apply to its harmonics too.
- **Modes:** they work in every processing mode. The linear-phase modes leave dynamic and all-pass bands out of the EQ, but those bands still add their harmonics.
- **Latency:** they add latency while any amount is above 0, on any band. See Processing modes, latency and linear phase.
- **AUTO GAIN** follows the EQ curve and does not count the harmonics.

The range that is used depends on the filter type:

| Filter type | Range that makes the harmonics |
|---|---|
| Bells, resonances, notches, band passes and all-pass types | around the band's frequency, as wide as its Q sets |
| Low shelves | below the corner frequency |
| High shelves | above the corner frequency |
| High pass | what passes, above the corner frequency |
| Low pass | what passes, below the corner frequency |
| Tilts | the whole signal |

## Instances: the INST menu, switching, renaming and mirroring

![Instance menu](images/instance-menu.png)

The instance badge at the top left shows the name of the instance this window edits. Next to it a small swatch shows the track colour when the host reports one. Click the badge for the instance menu:

- **Edit in this window:** every OpenEQ instance in the same host process, by name. The instance this window belongs to is marked "(this plug-in)"; the instance being edited is ticked. Choose another instance and this window edits it: every control, the graph and the meters then belong to that instance. The badge then reads "EDITING name" and lights up. Choose "(this plug-in)" to go back. If the instance being edited is removed, the window returns to its own instance.
- **Rename name...:** names the instance being edited. The name is shown in the instance menu of every OpenEQ window and is saved with the session, but not in presets or A/B slots. Leave it empty to go back to the track name.
- **Mirror parameters of name with:** links this window's own instance with another one, both ways. Every parameter edit or automation on either side is copied to the other. Choose **Off** to unlink. The link ends automatically when the other instance is removed. The link itself is not saved with the session.

Names: OpenEQ uses the name you typed with Rename first, then the track name the host reports, then "Instance N". Duplicate names get " (2)" and so on. Hosts that do not send track names (some Audio Unit hosts) show "Instance N"; use Rename there.

Only instances in the same host process are listed. A host that runs each plug-in in its own process, or in a separate sandbox, cannot show other instances; the menu then reads "No other OpenEQ instance in this process. Hosts that run each plug-in in its own process cannot show them here." and the mirror submenu is not shown.

## Settings

The Settings key opens a modal settings sheet. Settings are global: they apply to every OpenEQ instance and are stored for your user account, not in the session. The sheet is scrolled with the wheel. Its foot holds **Close**, **Reset Settings** (restore the defaults) and **Restore Size** (set the window back to 1500 x 860 times the GUI scale).

| Setting | Choices | Default |
|---|---|---|
| Reverse mouse wheel direction on knobs and the graph | on/off | off |
| Fine-tune modifier | None, Shift, Ctrl, Alt, Command | Shift |
| Wheel invert modifier (reverses the wheel) | None, Shift, Ctrl, Alt, Command | Command |
| Click knob to reset with | None, Shift, Ctrl, Alt, Command | Command |
| Double-click on a knob | Reset to default, Type a value | Reset to default |
| Ctrl/Command + right-click on a band deletes it | on/off | on |
| Double right-click on empty graph enables spectrum grab | on/off | on |
| New band stereo mode | Always last created, By selection, Always default | Always last created |
| Default stereo mode | the six stereo modes | Stereo |
| Knob drag speed | 25% to 400% | 100% |
| Knob wheel speed | 25% to 400% | 100% |
| Frequency drag speed | 10% to 400% | 100% |
| Frequency wheel speed | 10% to 400% | 100% |
| Gain drag speed | 10% to 400% | 100% |
| Gain wheel speed | 10% to 400% | 100% |
| Q drag speed | 10% to 400% | 100% |
| Q wheel speed | 10% to 400% | 100% |
| Gain knob limited to the displayed dB range | on/off | off |
| Gain knob speed follows the displayed dB range | on/off | off |
| Show band numbers on the graph | on/off | off |
| Show cursor axes with frequency and gain | on/off | off |
| Spectrum centre frequency (analyzer tilt pivot) | 20 Hz to 20 kHz | about 548 Hz |
| Show a remove button on the floating band controller | on/off | off |
| Show readout for the selected band | on/off | on |
| Floating band controller | All, Monitor only, Off | All |
| Analyzer refresh | 15, 30, 60 Hz | 30 Hz |
| GUI scale | 80%, 90%, 100%, 110%, 125%, 150% | 100% |
| Theme | Graphite, Light, High contrast | Graphite |
| Save current colours as a theme file... | file, saved in the OpenEQ `Themes` folder | - |
| Load theme file (.opeq_theme)... | file | - |
| Favourite types (shown first in the band menu) | a grid of all 48 filter types | none |

## Hotkeys

Keys for the whole editor window (no Command modifier):

| Key | Action |
|---|---|
| C or Space | Open or close the inspector dock |
| M | Move the dock between its default place and near the top left of the graph |
| R | Put the dock back at its default place |
| 1, 2, 3, 4, 5, 6 | EQ, DYN, SPLIT, RESO, LIST, HARM pages |
| E | Open or close the DSP ENGINE popover |
| I | Open or close the MASTER I/O popover |
| K | Show or hide the piano keyboard |
| Left / Right | Previous or next band |
| Escape | Close an alert, the settings sheet, or a popover |

Command-key edits: Command+Z undo, Command+Shift+Z or Command+Y redo, Command+C copy the selected band, Command+V paste, Command+D duplicate, Delete or Backspace remove the selected bands.

## Parameter reference

OpenEQ exposes 1,486 parameters to the host: 45 for each of the 32 bands (1,440) and 46 global ones. The 132 harmonics parameters come after all the others, so the order of the first 1,354 is that of 1.2.0. Hosts list them by name, such as "Band 1 Frequency".

### Per-band naming

Band parameter IDs are `bN_suffix`, where N counts from **0**: band 1 is `b0_`, band 32 is `b31_`. Host names count from 1: "Band 1 ..." to "Band 32 ...". For example, band 5's frequency has the ID `b4_freq` and the name "Band 5 Frequency".

### The 45 per-band parameters

Default frequency: band n starts at 60 Hz x 1.75^(n-1), limited to 20 kHz (band 1 60 Hz, band 2 105 Hz, band 3 184 Hz, band 4 322 Hz, ... band 11 16.2 kHz, bands 12 to 32 20 kHz). Bands 1 to 3 start on and shown; the others start off.

| ID suffix | Host name ("Band n ...") | Control | Range | Default |
|---|---|---|---|---|
| `_active` | Active | EQ: On (dock header); LIST: power dot | on/off | on for bands 1-3, else off |
| `_type` | Type | EQ: TYPE | 48 types (see the EQ page) | Bell |
| `_freq` | Frequency | EQ: FREQ, graph node | 20 Hz to 20 kHz | see above |
| `_gain` | Gain | EQ: GAIN, graph node | -30 to +30 dB | 0 dB |
| `_q` | Q | EQ: Q, wheel, floating Q handle | 0.025 to 40 | 1.0 |
| `_slope` | Slope | none (old sessions only) | 6, 12, 24, 36, 48, 72, 96 dB/oct | 12 dB/oct |
| `_stereo` | Stereo Mode | EQ: STEREO | Stereo, Mid, Side, Left, Right, Mid Side | Stereo |
| `_solo` | Solo | EQ: Solo (dock header) | on/off | off |
| `_dynOn` | Dynamic On | EQ: DYN quick key; DYN: DYNAMICS | on/off | off |
| `_dynThresh` | Dyn Threshold | DYN Main: THRESH | -60 to 0 dB, 1 dB steps | -24 dB |
| `_dynRange` | Dyn Range | none (old sessions only) | -30 to +30 dB | +6 dB |
| `_dynAtk` | Dyn Attack | DYN Main: ATTACK | 1 to 500 ms | 15 ms |
| `_dynRel` | Dyn Release | DYN Main: RELEASE | 1 to 2000 ms | 150 ms |
| `_shown` | Shown | none (set by creating and removing bands) | on/off | as `_active` |
| `_dynAct` | Dyn Action | none (old sessions only) | Above, Below | Above |
| `_dynKnee` | Dyn Knee | DYN Main: KNEE | 0 to 24 dB | 0 dB |
| `_dynSrc` | Dyn Source | DYN Detector / SC: Source | Follow, Left, Right, Mid, Side, External | Follow |
| `_dynBlend` | Dyn Relative | DYN Detector / SC: REL | 0% to 100% | 0% |
| `_dynAhead` | Dyn Lookahead | DYN Main: AHEAD | 0 to 20 ms | 0 ms |
| `_dynTrans` | Dyn Transient | DYN Main: ONSETS | 0% to 100% | 0% |
| `_dynAuto` | Dyn Auto | DYN Main: AUTO | on/off | off |
| `_dynDetLink` | Dyn Detector Link | DYN Detector / SC: LINK | on/off | on |
| `_dynDetFreq` | Dyn Detector Frequency | DYN Detector / SC: FREQ | 20 Hz to 20 kHz | the band's default frequency |
| `_dynDetQ` | Dyn Detector Q | DYN Detector / SC: Q | 0.025 to 40 | 1.0 |
| `_dynBelowOn` | Dyn Below On | DYN Main: Below ON | on/off | off |
| `_dynBelowRange` | Dyn Below Range | DYN Main: Below RANGE | -30 to +30 dB | +6 dB |
| `_dynBelowRatio` | Dyn Below Ratio | DYN Main: Below RATIO | 0% to 200% | 100% (inf:1) |
| `_dynAboveOn` | Dyn Above On | DYN Main: Above ON | on/off | off |
| `_dynAboveRange` | Dyn Above Range | DYN Main: Above RANGE | -30 to +30 dB | -6 dB |
| `_dynAboveRatio` | Dyn Above Ratio | DYN Main: Above RATIO | 0% to 200% | 100% (inf:1) |
| `_dynRelFree` | Dyn Relative Free | DYN Detector / SC: FREE | on/off | off |
| `_dynRelFreq` | Dyn Relative Frequency | DYN Detector / SC: relative FREQ | 20 Hz to 20 kHz | the band's default frequency |
| `_dynRelQ` | Dyn Relative Q | DYN Detector / SC: relative Q | 0.025 to 40 | 1.0 |
| `_dynRelSrc` | Dyn Relative Source | DYN Detector / SC: relative Source | Energy, Left, Right, Mid, Side, External | Energy |
| `_pan` | Pan | EQ: PAN | L100 to R100 (-100 to +100) | C (0) |
| `_slopeN` | Slope | EQ: SLOPE / ATTEN, floating slope handle | 0 to 1 (see below) | 0 |
| `_splitOn` | Split On | EQ: SPLIT quick key; SPLIT: ON | on/off | off |
| `_splitTrans` | Split Transient Gain | SPLIT: TRANSIENT, green node | -30 to +30 dB | 0 dB |
| `_splitTail` | Split Tail Gain | SPLIT: TONAL, blue node | -30 to +30 dB | 0 dB |
| `_phase` | Phase | EQ and SPLIT: PHASE | -1 to +1 (shown as %) | 0 (linear) |
| `_suppress` | Suppressor Focus | RESO: FOCUS Bn | -100% to +100% | 0% |
| `_harmonic2` | 2nd Harmonic | HARM: 2ND | 0% to 100%, 1% steps | 0% |
| `_harmonic3` | 3rd Harmonic | HARM: 3RD | 0% to 100%, 1% steps | 0% |
| `_harmonic4` | 4th Harmonic | HARM: 4TH | 0% to 100%, 1% steps | 0% |
| `_harmonic5` | 5th Harmonic | HARM: 5TH | 0% to 100%, 1% steps | 0% |

Slope (`_slopeN`) is a normalised 0 to 1 control that sets the filter order. For bells, shelves and notches the readout runs 12 dB/oct at 0, 24 at 0.5, 48 at 0.75 and 96 at 1. For cuts and band pass, 0 is off, 0.5 is 12 dB/oct, 0.75 is 48 and 1 is 96 dB/oct. Typing a number above 1 into the SLOPE knob reads it as dB/oct. For the VT LS type the same control is an attenuation amount (ATTEN).

### The 46 global parameters

| ID | Host name | Control | Range | Default |
|---|---|---|---|---|
| `processingMode` | Processing Mode | MODE (top bar) | Zero Latency, Linear Phase, Analog, Mix, Analog ZL | Zero Latency |
| `linearPhaseQuality` | Linear Phase Quality | DSP ENGINE: QUALITY | Low, Medium, High, Maximum | Medium |
| `outputGain` | Output Gain | MASTER I/O: OUTPUT (OUT rail pill) | -24 to +24 dB | 0 dB |
| `stereoWidth` | Stereo Width | MASTER I/O: WIDTH | 0% to 200% | 100% |
| `bypass` | Bypass | BYPASS (top bar) | on/off | off |
| `polarity` | Polarity Invert | Ø (top bar) | on/off | off |
| `autoGain` | Auto Gain | MASTER I/O: AUTO GAIN | on/off | off |
| `drive` | Drive | MASTER I/O: DRIVE | 0 to 1 (0% to 100%) | 0 |
| `spectralAmount` | Spectral Amount | RESO: DEPTH | 0% to 100% | 0% (off) |
| `spectralThresh` | Spectral Floor | RESO: FLOOR | -100 to 0 dB | -80 dB |
| `spectralFreq` | Spectral Frequency | RESO: FREQ | 20 Hz to 20 kHz | 3 kHz |
| `spectralOct` | Spectral Width | RESO: WIDTH | 0.1 to 10 octaves (10 = ALL) | 10 (ALL) |
| `spectralSharp` | Spectral Sharpness | RESO: SHARP | 0% to 100% | 50% |
| `spectralSelect` | Spectral Selectivity | RESO: SELECT | 0% to 100% | 35% |
| `spectralAttack` | Spectral Attack | RESO: ATTACK | 0 to 1, shown as 1 ms to 500 ms | 0.2 (about 3 ms) |
| `spectralRelease` | Spectral Release | RESO: RELEASE | 0 to 1, shown as 20 ms to 2 s | 0.3 (about 80 ms) |
| `spectralMix` | Spectral Mix | RESO: MIX | 0% to 100% | 100% |
| `spectralLink` | Spectral Stereo Link | RESO: LINK | 0% to 100% | 100% |
| `spectralHard` | Spectral Hard Mode | RESO: HARD | on/off | off |
| `spectralDelta` | Spectral Delta | RESO: DELTA | on/off | off |
| `spectralMS` | Spectral Mid/Side | RESO: M/S | on/off | off |
| `spectralSidechain` | Spectral Sidechain | RESO: SC | on/off | off |
| `gainScale` | Gain Scale | MASTER I/O: SCALE | -200% to +200% | 100% |
| `sideGain` | Side Level | MASTER I/O: SIDE | -100 dB (silence) to +12 dB | 0 dB |
| `outputPan` | Output Pan | MASTER I/O: PAN | L100 to R100 (-100 to +100) | C (0) |
| `ultraPrecision` | 117-bit Precision | DSP ENGINE: 117-BIT | on/off | off |
| `mixCrossover` | Mix Crossover | DSP ENGINE: MIX XOVER | 500 Hz, 1 kHz, 2 kHz, 4 kHz, 8 kHz | 1 kHz |
| `oversample2x` | 2x Oversampling | DSP ENGINE: 2x OVERSAMPLE | on/off | off |
| `lookaheadOn` | Lookahead | DYN Main: GLB | on/off | off |
| `lookaheadMs` | Lookahead Time | DYN Main: GLB MS | 0 to 20 ms | 0 ms |
| `splitSource` | Split Source | SPLIT: SOURCE | Full Mix, Drums, Percussive, Instrument, Vocal | Full Mix |
| `splitSeparation` | Transient Separation | SPLIT: SEPARATION | 0% to 100% | 50% |
| `splitDecay` | Transient Decay | SPLIT: DECAY | 0% to 100% | 50% |
| `splitSmoothingMs` | Split Smoothing | SPLIT: SMOOTH | 0 to 50 ms | 5 ms |
| `splitSolo` | Split Solo | SPLIT: SOLO T / SOLO S; graph TRANSIENT / TONAL keys | Off, Transient, Tonal | Off |
| `windowShape` | Window Shape | DSP ENGINE: WINDOW | Blackman-Harris, Kaiser, Hann, Hamming, Blackman, Rectangular | Blackman-Harris |
| `windowParameter` | Window Parameter | DSP ENGINE: TIGHTNESS | 0 to 1 (0% to 100%) | 0 (None) |
| `renderQuality` | Render Quality | DSP ENGINE: OFFLINE Q | Realtime, Low, Medium, High, Maximum | Realtime |
| `renderOversample` | Render Oversampling | DSP ENGINE: OFFLINE OS | Realtime, Off, 2x | Realtime |
| `impulsePadding` | Impulse Padding | DSP ENGINE: PADDING | Short, Normal, Full | Normal |
| `digitalPlus` | Digital+ Steps | DSP ENGINE: DIGITAL+ | Off, 1, 2, 3, 4 | Off |
| `inputGain` | Input Trim | MASTER I/O: TRIM (IN rail pill) | -24 to +24 dB, 1 dB steps | 0 dB |
| `harmonic2` | Output 2nd Harmonic | MASTER I/O: 2ND | 0% to 100%, 1% steps | 0% |
| `harmonic3` | Output 3rd Harmonic | MASTER I/O: 3RD | 0% to 100%, 1% steps | 0% |
| `harmonic4` | Output 4th Harmonic | MASTER I/O: 4TH | 0% to 100%, 1% steps | 0% |
| `harmonic5` | Output 5th Harmonic | MASTER I/O: 5TH | 0% to 100%, 1% steps | 0% |

Not parameters, and not saved: MONITOR, frequency audition, detector LISTEN, the analyzer view, the graph range, the FFT display settings, the analyzer tilt, Grab and the Keys strip.

## Host notes

- **Formats:** Audio Unit, VST3, CLAP, LV2 and AAX on macOS 11 or later (universal); VST3, CLAP and LV2 on Windows (x64) and Linux (x86_64). There is no Standalone application in this release.
- **Latency:** OpenEQ reports its latency to the host every time it changes (see Processing modes). Hosts that compensate plug-in delay need that to stay aligned; some hosts apply a new latency only when playback restarts.
- **Sidechain:** route a mono or stereo signal to the "Sidechain" input to use External detection, the suppressor's SC switch and the SIDE view.
- **Offline rendering:** OFFLINE Q and OFFLINE OS in the DSP ENGINE popover apply only when the host renders offline. Leave both on Realtime to render exactly what you hear.
- **2x OVERSAMPLE** re-prepares the plug-in. Switching it while playing leaves a short gap in the audio and changes the reported latency.
- **Window size:** some hosts do not let plug-in windows resize or go full screen. Use the GUI scale setting instead.
- **Track names:** the instance menu uses the track name and colour when the host reports them. Not every host does, and some Audio Unit hosts do not; use Rename there.
- **Process isolation:** hosts that run each plug-in in its own process (or sandbox) cannot list other instances in the INST menu, and mirroring is then not available.
- **Automation:** all 1,486 parameters can be automated. Automation is not recorded in OpenEQ's undo history.

## Known issues

Final 1.2.0 validator, host and hash results: the macOS validators and the REAPER 7.80 CLAP host checks passed, and SHA-256 checksums, sizes and `opengrid-manifest.json` are on the v1.2.0 GitHub release page. Limits reported honestly by the QA pass: REAPER Audio Unit and VST3 host sweeps were shadowed on the test machine by previously installed system 1.1.0 bundles in `/Library/Audio/Plug-Ins/`; Pro Tools AAX acceptance was not run because replacing system `/Library/` bundles needed administrator credentials not supplied in this session; dedicated LV2 host renders and long-session listening checks were not repeated separately for 1.2.0. The following come from the code and the design:

- The AAX has no page tables: the AAX validator reports that test as failed, and control surfaces map parameters by default order. The signed-build AAX validator passes 5 of 6 tests (its page-table load test fails as expected because AAX page tables are not included).
- Windows and Linux builds are checked with automated tests and validators on CI and have not yet been tried in a DAW host.
- Linear-phase modes leave dynamic and all-pass bands out and use the band gain alone for split bands. Changing FIR quality resets the overlap and may produce a discontinuity.
- Hosts that isolate each plug-in in its own process cannot share the cross-instance registry; the INST menu then lists no other instances and mirroring is unavailable.
- MONITOR, frequency audition, detector LISTEN, the analyzer view, the graph range, the FFT display settings, the analyzer tilt, Grab and the Keys strip are temporary and not saved.
- Nobody has yet listened to the newer audio paths in a long session.

Please report reproducible problems with the host name and version, the sample rate, the buffer size and the steps that reproduce them.

## Licence and trademarks

Copyright (c) 2026 Marcos Quirino Deida.

- **Source code:** OpenEQ's source code is available under the MIT License (`LICENSE`).
- **Official binaries:** the official compiled OpenEQ plug-ins and installers are freeware under the OpenEQ Binary Freeware License (`BINARY_LICENSE.txt`). You may use them free of charge, including for commercial work, under the terms in that file.
- **Third-party components:** the 1.2.0 binaries are built with OpenPluginSDK, GoodLookin DRI, Source Sans Pro and the Rust crates listed in `rust/openeq/THIRD_PARTY_LICENSES.md`; the legacy 1.0.3 Beta source uses JUCE and GoodLookinUI. All are listed with their licence texts in `THIRD_PARTY_LICENSES.md`, which ships with every release.

VST is a trademark of Steinberg Media Technologies GmbH. Audio Units is a trademark of Apple Inc. AAX and Pro Tools are trademarks of Avid Technology, Inc. macOS is a trademark of Apple Inc. All other trademarks are the property of their respective owners.
