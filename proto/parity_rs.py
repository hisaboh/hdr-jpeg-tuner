"""Compare the Rust implementation (target/release/h2s) with this prototype's outputs.

Usage: .venv/bin/python proto/parity_rs.py [--methods mertens,bt2390,guided]
Needs `cargo build --release` and `python proto/compare.py` (out/<name>/<method>.jpg at 2400px).
Fails when the mean difference > 2/255 or p99 > 8/255.
"""
import argparse, pathlib, subprocess, sys, tempfile
import numpy as np
from PIL import Image

ROOT = pathlib.Path(__file__).resolve().parent.parent
ap = argparse.ArgumentParser()
ap.add_argument('--methods', default='mertens,bt2390,guided')
ap.add_argument('--size', type=int, default=2400)
a = ap.parse_args()
exe = ROOT / 'target/release/h2s'
bad = 0
with tempfile.TemporaryDirectory() as tmp:
    print(f'{"image":10s} {"method":8s} {"mean":>6s} {"p99":>5s} {"max":>4s}  (0-255)')
    for src in sorted((ROOT / 'sample/hdr').glob('*.JPG')):
        for m in a.methods.split(','):
            ref = ROOT / 'out' / src.stem / f'{m}.jpg'
            if not ref.exists():
                continue
            out = pathlib.Path(tmp) / f'{src.stem}_{m}.jpg'
            subprocess.run([exe, 'render', src, '--size', str(a.size), '--method', m, '--sdr', '100', '-o', out],
                           check=True, capture_output=True)
            x = np.asarray(Image.open(out).convert('RGB'), np.float32)
            y = np.asarray(Image.open(ref).convert('RGB'), np.float32)
            d = np.abs(x - y)
            ok = d.mean() <= 2 and np.percentile(d, 99) <= 8
            bad += not ok
            print(f'{src.stem:10s} {m:8s} {d.mean():6.2f} {np.percentile(d, 99):5.1f} {d.max():4.0f}  {"" if ok else "NG"}')
print('OK' if bad == 0 else f'{bad} NG')
sys.exit(1 if bad else 0)
