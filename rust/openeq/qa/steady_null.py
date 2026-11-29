#!/usr/bin/env python3
"""Steady-state null for the kernel modes: renders both builds with --save and compares only after
`skip` seconds, when both have their final kernel (the kernels are designed on a worker thread, so the
moment they arrive differs between the two builds). python3 qa/steady_null.py <case filter>"""
import os, struct, subprocess, sys, wave
sys.argv += ['']
import importlib.util
spec = importlib.util.spec_from_file_location('ns', os.path.join(os.path.dirname(__file__), 'null_sweep.py'))
HERE = os.path.dirname(os.path.abspath(__file__))
src = open(os.path.join(HERE, 'null_sweep.py')).read().split('flt = sys.argv')[0]
g = {'__file__': os.path.join(HERE, 'null_sweep.py'), '__name__': 'x'}
exec(src, g)
def read(p):
    data = open(p, 'rb').read(); pos = 12; fmt = None; body = b''
    while pos + 8 <= len(data):
        cid, size = data[pos:pos + 4], struct.unpack('<I', data[pos + 4:pos + 8])[0]
        chunk = data[pos + 8:pos + 8 + size]
        if cid == b'fmt ': fmt = struct.unpack('<HHIIHH', chunk[:16])
        if cid == b'data': body = chunk
        pos += 8 + size + (size & 1)
    tag, ch, sr, _, _, bits = fmt
    n = len(body) // (ch * bits // 8)
    vals = struct.unpack('<%df' % (n * ch), body[:n * ch * 4]) if tag == 3 else [v / 2 ** 31 for v in struct.unpack('<%di' % (n * ch), body[:n * ch * 4])]
    return [[vals[i * ch + c] for i in range(n)] for c in range(ch)], sr
for name, s, inp, tol in g['cases']:
    if sys.argv[1] not in name:
        continue
    out = os.path.join(HERE, '..', 'target', 'null-' + name.replace(' ', '_'))
    auto = ','.join(f'0:{g["jh"](k)}={g["norm"](k, v):.9f}' for k, v in s.items())
    subprocess.run([g['TOOL'], 'null', g['ORIG'], g['PORT'], '--input', 'noise:4', '--tolerance', '1', '--param-map', os.path.join(HERE, 'param-map.json'), '--save', out] + (['--automation', auto] if auto else []), capture_output=True)
    files = sorted(os.listdir(out))
    a, sr = read(os.path.join(out, [f for f in files if 'original' in f][0]))
    b, _ = read(os.path.join(out, [f for f in files if 'port' in f][0]))
    import math
    for c in range(len(a)):
        start = int(1.5 * sr)
        d = [x - y for x, y in zip(a[c][start:], b[c][start:])]
        rms = math.sqrt(sum(v * v for v in d) / len(d)) if d else 0
        sig = math.sqrt(sum(v * v for v in a[c][start:]) / len(d)) if d else 1
        print(f'{name:28s} ch{c}: after 1.5 s max {max(map(abs, d)):.3g}, diff {20*math.log10(rms/sig+1e-30):.1f} dB re signal')
