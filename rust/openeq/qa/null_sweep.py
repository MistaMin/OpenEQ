#!/usr/bin/env python3
"""Nulls the port (ids map one to one: param-map.json, since two parameters share each "Band N Slope" name) against the installed JUCE OpenEQ CLAP over many settings.
   python3 qa/null_sweep.py [filter]   (run from the crate folder after scripts/build.sh)"""
import json, math, os, re, subprocess, sys
HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(HERE, '../../../../../Dependencies/OpenPluginSDK/target/release/openplugin-port')
ORIG = os.path.expanduser('~/Library/Audio/Plug-Ins/CLAP/OpenEQ.clap')
PORT = os.path.join(HERE, '../dist/OpenEQ.clap')
gen = open(os.path.join(HERE, '../tools/gen_params.py')).read()
ns = {'__file__': os.path.join(HERE, '../tools/gen_params.py')}
exec(gen.split("scans = {'__file__': os.path.join(HERE, '../tools/gen_params.py')}")[0], ns)  # the parameter list, without writing anything
P = {p[0]: p for p in ns['params']}
CH = ns['CHOICES']

def jh(s):
    r = 0
    for c in s: r = (31 * r + ord(c)) & 0xffffffff
    return r

def norm(pid, v):
    _, _, kind, r, _ = P[pid]
    if kind == 'bool': return 1.0 if v else 0.0
    if kind == 'choice': return v / (len(CH[r]) - 1)
    lo, hi, _, skew = r
    return ((v - lo) / (hi - lo)) ** skew

def case(name, settings, inp='noise:2', tol=1e-4):
    return (name, settings, inp, tol)

T = ns['FILTER_TYPES']
cases = [case('defaults', {}, 'sweep:2')]
for i, t in enumerate(T):
    cases.append(case(f'type {t}', {'b0_type': i, 'b0_gain': 6.0, 'b0_q': 2.0, 'b0_freq': 1000.0, 'b0_slopeN': 0.5}))
for sl in (0.0, 0.2, 0.62, 0.9):
    for t in (0, 1, 3, 4, 5, 6):
        cases.append(case(f'slope {sl} {T[t]}', {'b0_type': t, 'b0_gain': -7.0, 'b0_freq': 400.0, 'b0_slopeN': sl}))
for m, mode in enumerate(CH['STEREO_MODES']):
    cases.append(case(f'stereo {mode} pan', {'b1_stereo': m, 'b1_gain': 8.0, 'b1_pan': 40.0, 'b1_freq': 300.0}))
cases += [
    case('dynamics above', {'b0_dynOn': 1, 'b0_dynAboveOn': 1, 'b0_dynThresh': -30, 'b0_gain': 0.0, 'b0_dynAboveRange': -9}),
    case('dynamics below relative', {'b0_dynOn': 1, 'b0_dynBelowOn': 1, 'b0_dynThresh': -20, 'b0_gain': 2.0, 'b0_dynBlend': 60, 'b0_dynRelFree': 1}),
    case('dynamics legacy lookahead', {'b0_dynOn': 1, 'b0_dynAct': 1, 'b0_dynRange': 6, 'b0_dynAhead': 5, 'b0_gain': 1.0}),
    case('global lookahead', {'lookaheadOn': 1, 'lookaheadMs': 10, 'b0_dynOn': 1, 'b0_dynAboveOn': 1}),
    case('linear phase', {'processingMode': 1, 'b0_gain': 6.0, 'b1_gain': -4.0}),
    case('analog', {'processingMode': 2, 'b0_gain': 6.0}),
    case('mix', {'processingMode': 3, 'b0_gain': 6.0, 'b1_stereo': 1, 'b1_gain': 3}),
    case('analog zl', {'processingMode': 4, 'b0_gain': 6.0}),
    case('linear phase kaiser short', {'processingMode': 1, 'windowShape': 1, 'windowParameter': 0.5, 'impulsePadding': 0, 'b0_gain': 5.0}),
    case('free phase', {'processingMode': 1, 'b0_gain': 6.0, 'b0_phase': 0.5}),
    case('split', {'b0_splitOn': 1, 'b0_splitTrans': 6.0, 'b0_splitTail': -6.0, 'b0_gain': 2.0}),
    case('split solo transient', {'b0_splitOn': 1, 'b0_splitTrans': 3.0, 'splitSolo': 1}),
    case('suppressor', {'spectralAmount': 0.8, 'b2_suppress': 0.5}),
    case('suppressor hard ms delta', {'spectralAmount': 0.6, 'spectralHard': 1, 'spectralMS': 1, 'spectralDelta': 1}),
    case('width side pan out', {'stereoWidth': 150, 'sideGain': -6, 'outputPan': 30, 'outputGain': -3}),
    case('input trim polarity', {'inputGain': -6, 'polarity': 1}),
    case('auto gain', {'autoGain': 1, 'b0_gain': 9.0}),
    case('gain scale', {'gainScale': -150, 'b0_gain': 6.0}),
    case('117-bit', {'ultraPrecision': 1, 'b0_gain': 6.0, 'b0_freq': 40.0, 'b0_q': 10.0}),
    case('digital plus', {'digitalPlus': 2, 'b0_gain': 6.0}),
    case('solo', {'b1_solo': 1, 'b1_gain': 6.0, 'b0_gain': -6.0}),
    case('bypass', {'bypass': 1, 'b0_gain': 6.0}),
    case('drive (oversampler differs)', {'drive': 0.5}, tol=1.0),
    case('2x oversampling (oversampler differs)', {'oversample2x': 1, 'b0_gain': 6.0}, tol=1.0),
]
flt = sys.argv[1] if len(sys.argv) > 1 else ''
rows = []
for name, s, inp, tol in cases:
    if flt and flt not in name:
        continue
    auto = ','.join(f'0:{jh(k)}={norm(k, v):.9f}' for k, v in s.items())
    cmd = [TOOL, 'null', ORIG, PORT, '--input', inp, '--tolerance', str(tol), '--param-map', os.path.join(HERE, 'param-map.json')] + (['--automation', auto] if auto else [])
    out = subprocess.run(cmd, capture_output=True, text=True, timeout=600).stdout
    rms = re.findall(r'RMS diff (-?[\d.inf]+) dB', out)
    mx = re.findall(r'max \|diff\| ([\d.e+-]+)', out)
    ok = out.strip().endswith('PASS')
    lat = re.findall(r'latency[^\n]*', out)
    rows.append((name, ok, max(map(float, mx)) if mx else None, rms))
    print(f"{'PASS' if ok else 'FAIL'}  {name:42s} max {max(map(float, mx)) if mx else '-'}  rms {rms}", flush=True)
    if not ok and not mx:
        print(out[-800:])
