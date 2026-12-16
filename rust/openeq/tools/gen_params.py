#!/usr/bin/env python3
"""Writes src/params.rs: the OpenEQ parameter table in the JUCE build's order, ranges, tapers and
defaults (Source/Parameters.h), with every host id pinned to what the JUCE build showed hosts
(the scans in ../port-scan). Run from the crate folder: python3 tools/gen_params.py"""
import json, math, os

HERE = os.path.dirname(os.path.abspath(__file__))
SCAN = os.path.join(HERE, '..', '..', 'port-scan')

FILTER_TYPES = ["Bell", "Low Shelf", "High Shelf", "High Pass", "Low Pass", "Notch", "Band Pass", "Tilt Shelf",
    "Allpass L", "Soft Bell", "Flat Tilt", "Flat Top", "Narrow Resonance", "Brickwall HP", "Brickwall LP", "Sword", "Allpass H",
    "E HP", "E LP", "E LS", "E HS", "E LMF", "E HMF", "E Low Bell", "E High Bell", "G LMF",
    "BritN HP", "BritN LS", "BritN Bell", "BritN HS", "250 Bell", "250 LS", "250 HS",
    "VT HP", "VT LP", "VT LS", "VT Boost", "VT Atten", "VT LMF", "VT HMF", "Tone Low", "Tone High",
    "Blue Low", "G LS", "G HS", "Blue High", "G HP", "G LP"]
CHOICES = {
    'FILTER_TYPES': FILTER_TYPES,
    'SLOPES': ["6 dB/oct", "12 dB/oct", "24 dB/oct", "36 dB/oct", "48 dB/oct", "72 dB/oct", "96 dB/oct"],
    'STEREO_MODES': ["Stereo", "Mid", "Side", "Left", "Right", "Mid Side"],
    'PROCESSING_MODES': ["Zero Latency", "Linear Phase", "Analog", "Mix", "Analog ZL"],
    'WINDOW_SHAPES': ["Blackman-Harris", "Kaiser", "Hann", "Hamming", "Blackman", "Rectangular"],
    'RENDER_QUALITIES': ["Realtime", "Low", "Medium", "High", "Maximum"],
    'RENDER_OVERSAMPLE': ["Realtime", "Off", "2x"],
    'IMPULSE_PADDING': ["Short", "Normal", "Full"],
    'DIGITAL_PLUS': ["Off", "1", "2", "3", "4"],
    'MIX_CROSSOVERS': ["500 Hz", "1 kHz", "2 kHz", "4 kHz", "8 kHz"],
    'LP_QUALITIES': ["Low", "Medium", "High", "Maximum"],
    'DYN_ACTIONS': ["Above", "Below"],
    'DYN_SOURCES': ["Follow", "Left", "Right", "Mid", "Side", "External"],
    'DYN_REL_SOURCES': ["Energy", "Left", "Right", "Mid", "Side", "External"],
    'SPLIT_SOURCES': ["Full Mix", "Drums", "Percussive", "Instrument", "Vocal"],
    'SPLIT_SOLOS': ["Off", "Transient", "Tonal"],
}

def skew_for_centre(lo, hi, c):
    return math.log(0.5) / math.log((c - lo) / (hi - lo))

FREQ = (20.0, 20000.0, 0.0, skew_for_centre(20.0, 20000.0, 1000.0))
QR = (0.025, 40.0, 0.0, skew_for_centre(0.025, 40.0, 1.0))
ATK = (1.0, 500.0, 1.0, skew_for_centre(1.0, 500.0, 20.0))
REL = (1.0, 2000.0, 1.0, skew_for_centre(1.0, 2000.0, 150.0))
def lin(lo, hi, step): return (lo, hi, step, 1.0)

params = []  # (id, name, kind, range or choices key, default)
def f(i, n, r, d): params.append((i, n, 'float', r, d))
def b(i, n, d): params.append((i, n, 'bool', None, 1.0 if d else 0.0))
def c(i, n, key, d): params.append((i, n, 'choice', key, float(d)))

for i in range(32):
    act = i < 3
    dfreq = min(20000.0, max(20.0, 60.0 * 1.75 ** i))
    # float32 rounding as JUCE stores it
    import struct
    dfreq = struct.unpack('f', struct.pack('f', 60.0 * struct.unpack('f', struct.pack('f', 1.75 ** i))[0]))[0]
    dfreq = min(20000.0, max(20.0, dfreq))
    B = f"Band {i+1} "; p = f"b{i}_"
    b(p+"active", B+"Active", act)
    c(p+"type", B+"Type", 'FILTER_TYPES', 0)
    f(p+"freq", B+"Frequency", FREQ, dfreq)
    f(p+"gain", B+"Gain", lin(-30, 30, 0.01), 0.0)
    f(p+"q", B+"Q", QR, 1.0)
    c(p+"slope", B+"Slope (Stepped)", 'SLOPES', 1)  # legacy stepped choice; name kept distinct from slopeN
    c(p+"stereo", B+"Stereo Mode", 'STEREO_MODES', 0)
    b(p+"solo", B+"Solo", False)
    b(p+"dynOn", B+"Dynamic On", False)
    f(p+"dynThresh", B+"Dyn Threshold", lin(-60, 0, 1), -24.0)
    f(p+"dynRange", B+"Dyn Range", lin(-30, 30, 1), 6.0)
    f(p+"dynAtk", B+"Dyn Attack", ATK, 15.0)
    f(p+"dynRel", B+"Dyn Release", REL, 150.0)
    b(p+"shown", B+"Shown", act)
    c(p+"dynAct", B+"Dyn Action", 'DYN_ACTIONS', 0)
    f(p+"dynKnee", B+"Dyn Knee", lin(0, 24, 1), 0.0)
    c(p+"dynSrc", B+"Dyn Source", 'DYN_SOURCES', 0)
    f(p+"dynBlend", B+"Dyn Relative", lin(0, 100, 0.1), 0.0)
    f(p+"dynAhead", B+"Dyn Lookahead", lin(0, 20, 0.1), 0.0)
    f(p+"dynTrans", B+"Dyn Transient", lin(0, 100, 0.1), 0.0)
    b(p+"dynAuto", B+"Dyn Auto", False)
    b(p+"dynDetLink", B+"Dyn Detector Link", True)
    f(p+"dynDetFreq", B+"Dyn Detector Frequency", FREQ, dfreq)
    f(p+"dynDetQ", B+"Dyn Detector Q", QR, 1.0)
    b(p+"dynBelowOn", B+"Dyn Below On", False)
    f(p+"dynBelowRange", B+"Dyn Below Range", lin(-30, 30, 1), 6.0)
    f(p+"dynBelowRatio", B+"Dyn Below Ratio", lin(0, 200, 0.1), 100.0)
    b(p+"dynAboveOn", B+"Dyn Above On", False)
    f(p+"dynAboveRange", B+"Dyn Above Range", lin(-30, 30, 1), -6.0)
    f(p+"dynAboveRatio", B+"Dyn Above Ratio", lin(0, 200, 0.1), 100.0)
    b(p+"dynRelFree", B+"Dyn Relative Free", False)
    f(p+"dynRelFreq", B+"Dyn Relative Frequency", FREQ, dfreq)
    f(p+"dynRelQ", B+"Dyn Relative Q", QR, 1.0)
    c(p+"dynRelSrc", B+"Dyn Relative Source", 'DYN_REL_SOURCES', 0)
    f(p+"pan", B+"Pan", lin(-100, 100, 0.1), 0.0)
    f(p+"slopeN", B+"Slope", lin(0, 1, 0.0001), 0.0)
    b(p+"splitOn", B+"Split On", False)
    f(p+"splitTrans", B+"Split Transient Gain", lin(-30, 30, 0.01), 0.0)
    f(p+"splitTail", B+"Split Tail Gain", lin(-30, 30, 0.01), 0.0)
    f(p+"phase", B+"Phase", lin(-1, 1, 0.01), 0.0)
    f(p+"suppress", B+"Suppressor Focus", lin(-1, 1, 0.01), 0.0)

c("processingMode", "Processing Mode", 'PROCESSING_MODES', 0)
c("linearPhaseQuality", "Linear Phase Quality", 'LP_QUALITIES', 1)
f("outputGain", "Output Gain", lin(-24, 24, 0.01), 0.0)
f("stereoWidth", "Stereo Width", lin(0, 200, 1), 100.0)
b("bypass", "Bypass", False)
b("polarity", "Polarity Invert", False)
b("autoGain", "Auto Gain", False)
f("drive", "Drive", lin(0, 1, 0.001), 0.0)
f("spectralAmount", "Spectral Amount", lin(0, 1, 0.001), 0.0)
f("spectralThresh", "Spectral Floor", lin(-100, 0, 0.1), -80.0)
f("spectralFreq", "Spectral Frequency", FREQ, 3000.0)
f("spectralOct", "Spectral Width", lin(0.1, 10, 0.01), 10.0)
for i, n, d in [("spectralSharp", "Spectral Sharpness", 0.5), ("spectralSelect", "Spectral Selectivity", 0.35),
                ("spectralAttack", "Spectral Attack", 0.2), ("spectralRelease", "Spectral Release", 0.3),
                ("spectralMix", "Spectral Mix", 1.0), ("spectralLink", "Spectral Stereo Link", 1.0)]:
    f(i, n, lin(0, 1, 0.001), d)
b("spectralHard", "Spectral Hard Mode", False)
b("spectralDelta", "Spectral Delta", False)
b("spectralMS", "Spectral Mid/Side", False)
b("spectralSidechain", "Spectral Sidechain", False)
f("gainScale", "Gain Scale", lin(-200, 200, 0.1), 100.0)
f("sideGain", "Side Level", lin(-100, 12, 0.1), 0.0)
f("outputPan", "Output Pan", lin(-100, 100, 0.1), 0.0)
b("ultraPrecision", "117-bit Precision", False)
c("mixCrossover", "Mix Crossover", 'MIX_CROSSOVERS', 1)
b("oversample2x", "2x Oversampling", False)
b("lookaheadOn", "Lookahead", False)
f("lookaheadMs", "Lookahead Time", lin(0, 20, 0.1), 0.0)
c("splitSource", "Split Source", 'SPLIT_SOURCES', 0)
f("splitSeparation", "Transient Separation", lin(0, 1, 0.001), 0.5)
f("splitDecay", "Transient Decay", lin(0, 1, 0.001), 0.5)
f("splitSmoothingMs", "Split Smoothing", lin(0, 50, 0.1), 5.0)
c("splitSolo", "Split Solo", 'SPLIT_SOLOS', 0)
c("windowShape", "Window Shape", 'WINDOW_SHAPES', 0)
f("windowParameter", "Window Parameter", lin(0, 1, 0.001), 0.0)
c("renderQuality", "Render Quality", 'RENDER_QUALITIES', 0)
c("renderOversample", "Render Oversampling", 'RENDER_OVERSAMPLE', 0)
c("impulsePadding", "Impulse Padding", 'IMPULSE_PADDING', 1)
c("digitalPlus", "Digital+ Steps", 'DIGITAL_PLUS', 0)
f("inputGain", "Input Trim", lin(-24, 24, 1), 0.0)

# Added after the JUCE build, so they follow its parameters: hosts keep the order they know (PR-3).
JUCE_COUNT = len(params)
HARMONICS = ["2nd", "3rd", "4th", "5th"]
for i in range(32):
    for k, n in enumerate(HARMONICS):
        f(f"b{i}_harmonic{k+2}", f"Band {i+1} {n} Harmonic", lin(0, 100, 1), 0.0)
for k, n in enumerate(HARMONICS):
    f(f"harmonic{k+2}", f"Output {n} Harmonic", lin(0, 100, 1), 0.0)

scans = {}
for fmt in ('clap', 'vst3', 'au'):
    ps = json.load(open(os.path.join(SCAN, f'openeq.{fmt}.manifest.json')))['plugin']['params']
    scans[fmt] = {p['id'] for p in ps if not (fmt == 'vst3' and 'bypass' in p['flags'])}

def juce_hash(s):
    r = 0
    for ch in s:
        r = (31 * r + ord(ch)) & 0xffffffff
    return r

# JUCE: CLAP takes the string hash, VST3 and AU the hash masked to 31 bits.
ids = [(juce_hash(p[0]), juce_hash(p[0]) & 0x7fffffff) for p in params]
assert JUCE_COUNT == 1354
assert {a for a, _ in ids[:JUCE_COUNT]} == scans['clap'] and {b for _, b in ids[:JUCE_COUNT]} == scans['vst3'] == scans['au']
assert len({b for _, b in ids}) == len(params)

def lit(x):
    s = repr(float(x))
    return s if ('.' in s or 'e' in s) else s + '.0'

def decimals(step):
    if step <= 0: return 7
    return max(0, round(-math.log10(step)))

out = ["// Generated by tools/gen_params.py from Source/Parameters.h and the JUCE build's scans. Do not edit.",
       "// PR-2, PR-3: the ids, order, ranges and host ids are the released JUCE build's; later parameters follow them.",
       "#![allow(clippy::excessive_precision)]",
       "use openplugin::prelude::*;",
       "use crate::params_text::*;", ""]
for k, v in CHOICES.items():
    out.append(f"pub static {k}: [&str; {len(v)}] = [{', '.join(json.dumps(x) for x in v)}];")
out.append("")
out.append(f"pub const PARAM_COUNT: usize = {len(params)};")
out.append("/// The JUCE NormalisableRange interval of each parameter (0 = continuous); values snap to it.")
out.append(f"pub static INTERVALS: [f32; {len(params)}] = [" + ", ".join(lit(p[3][2]) if p[2]=='float' else ('1.0') for p in params) + "];")
out.append(f"pub static PARAMS: [ParamInfo; {len(params)}] = [")
for pid, name, kind, r, d in params:
    cl = juce_hash(pid); vs = au = cl & 0x7fffffff
    if kind == 'float':
        lo, hi, step, skew = r
        s = f'ParamInfo::new("{pid}", "{name}", {lit(lo)}, {lit(hi)}, {lit(d)}, Unit::None)'
        if abs(skew - 1.0) > 1e-12:
            s += f'.with_taper(Taper::Skew(Skew::new({skew!r})))'
        s += f'.with_text(fmt{decimals(step)}, parse_num).with_normalized_in(HostSpace::CLAP.union(HostSpace::SHELLS))'
    elif kind == 'bool':
        s = f'ParamInfo::new("{pid}", "{name}", 0.0, 1.0, {lit(d)}, Unit::Toggle).with_normalized_in(HostSpace::CLAP)'
    else:
        ch = CHOICES[r]
        s = f'ParamInfo::new("{pid}", "{name}", 0.0, {lit(len(ch)-1)}, {lit(d)}, Unit::Choice).with_choices(&{r}).with_normalized_in(HostSpace::CLAP)'
    if pid == 'bypass':
        pass  # the plugin's own bypass stays an ordinary parameter, as in the JUCE build
    if vs == au and vs == cl:
        s += f'.with_host_id({vs:#010x})'
    else:
        s += f'.with_clap_id({cl:#010x}).with_vst3_id({vs:#010x}).with_au_id({au:#010x})'
    s += f'.with_aax_id("{pid}")'
    out.append("    " + s + ",")
out.append("];")
import re
def const_name(pid):
    return re.sub(r'(?<!^)(?=[A-Z])', '_', pid).upper().replace('+','')
out.append("")
out.append("/// Offsets of a band's parameters inside its block of BAND_STRIDE (Params::bandParameterIDs order).")
out.append("pub mod band {")
band_ids = [p[0][3:] for p in params[:41]]
for k, b in enumerate(band_ids):
    out.append(f"    pub const {const_name(b)}: usize = {k};")
out.append("}")
out.append("pub const BAND_STRIDE: usize = 41;")
out.append("pub const NUM_BANDS: usize = 32;")
out.append("/// Index of band parameter `offset` of band `b`.")
out.append("pub const fn bp(b: usize, offset: usize) -> usize { b * BAND_STRIDE + offset }")
out.append("/// Indices of the global parameters.")
out.append("pub mod g {")
for k, p in enumerate(params[32*41:JUCE_COUNT]):
    out.append(f"    pub const {const_name(p[0])}: usize = {32*41+k};")
out.append("}")
out.append("/// The harmonic amounts (2nd, 3rd, 4th, 5th) sit after the globals, outside the bands' BAND_STRIDE blocks.")
out.append(f"pub const NUM_HARMONICS: usize = {len(HARMONICS)};")
out.append("/// Index of harmonic `k` (0 = 2nd) of band `b`.")
out.append(f"pub const fn hp(b: usize, k: usize) -> usize {{ {JUCE_COUNT} + b * NUM_HARMONICS + k }}")
out.append("/// Index of harmonic `k` (0 = 2nd) of the main output.")
out.append("pub const fn hp_out(k: usize) -> usize { hp(NUM_BANDS, k) }")
assert all(params[i*41+k][0] == f"b{i}_{band_ids[k]}" for i in range(32) for k in range(41))
open(os.path.join(HERE, '..', 'src', 'params.rs'), 'w').write("\n".join(out) + "\n")
print("wrote", len(params), "parameters")
