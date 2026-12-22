"""Conformance test of Rust outputs with libultrahdr (ADR 0014).

For each sample and setting: `h2s` writes an Ultra HDR, `ultrahdr_app` (brew install libultrahdr)
must recognize it (-P) and its linear HDR decode must match our reconstruction and the
target HDR (original HDR x strength; checked at full resolution only).

Usage: .venv/bin/python proto/conformance.py [--size 2400 | --size 0 (full resolution)] [--images BF_00344,...]
Fails when libultrahdr cannot read a file, or the HDR error exceeds mean 0.03 (0.04 with a reduced-size
gain map) / p99 0.25 stops.
"""
import argparse, pathlib, shutil, subprocess, sys, tempfile
import numpy as np
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import uhdr

ROOT = pathlib.Path(__file__).resolve().parent.parent
EXE = ROOT / 'target/release/h2s'
SETTINGS = [  # (label, h2s args, hdr strength, compare with the target HDR)
    ('hdr50', ['--hdr', '50'], 0.5, True),
    ('mertens', ['--method', 'mertens', '--sdr', '100', '--gm', 'full'], 1.0, True),
    ('bt2390_h125', ['--method', 'bt2390', '--sdr', '100', '--hdr', '125', '--gm', 'full'], 1.25, True),
    ('guided75_h75', ['--method', 'guided', '--sdr', '75', '--hdr', '75', '--gm', 'full'], 0.75, True),
    # default format (same as the original gain map): fine texture follows the new SDR, so
    # only decoder agreement is checked
    ('mertens_orig', ['--method', 'mertens', '--sdr', '100', '--gm', 'original'], 1.0, False),
]

ap = argparse.ArgumentParser()
ap.add_argument('--size', type=int, default=2400, help='long side; 0 = full resolution (convert)')
ap.add_argument('--images', default='BF_00307,BF_00318,BF_00331,BF_00344')
a = ap.parse_args()
app = shutil.which('ultrahdr_app')
if not app:
    sys.exit('ultrahdr_app not found (brew install libultrahdr)')

L = lambda x: np.log2(np.maximum(x, 0) + 1 / 64)
bad = 0
print(f'{"image":9s} {"setting":13s} {"lib reads":9s} {"lib vs ours":>15s} {"lib vs target":>15s}  (stops: mean / p99)')
with tempfile.TemporaryDirectory() as tmp:
    tmp = pathlib.Path(tmp)
    for name in a.images.split(','):
        src = ROOT / 'sample/hdr' / f'{name}.JPG'
        orig = uhdr.load(str(src))
        for label, args, k, check_target in SETTINGS:
            out = tmp / f'{name}_{label}.jpg'
            if a.size:
                if not any(x == '--method' for x in args) or 'original' in args:
                    continue  # metadata-only changes and the original gain map format: full resolution only
                cmd = [EXE, 'render', src, '--size', str(a.size), '--uhdr', *args, '-o', out]
            else:
                cmd = [EXE, 'convert', src, *args, '-o', out]
            subprocess.run(cmd, check=True, capture_output=True)
            probe = subprocess.run([app, '-m', '1', '-P', '-j', out], capture_output=True, text=True).stdout
            reads = 'Ultra HDR Image: Yes' in probe
            raw = tmp / 'lib.raw'
            subprocess.run([app, '-m', '1', '-j', out, '-o', '0', '-O', '4', '-z', raw], check=True, capture_output=True)
            u = uhdr.load(str(out))
            h, w = u.sdr.shape[:2]
            lib = np.fromfile(raw, np.float16).reshape(h, w, 4)[..., :3].astype(np.float32)
            ours = u.hdr_linear()
            e1 = np.abs(L(lib) - L(ours))
            # decoders upsample a reduced-size gain map differently (libultrahdr vs ours): allow more there
            half_res = u.gainmap.shape[1] < w
            ok = reads and e1.mean() < (0.04 if half_res else 0.03) and np.percentile(e1, 99) < 0.25
            col2 = '      -'
            if not a.size and check_target:  # the target is only well defined at full resolution
                e2 = np.abs(L(lib) - L(orig.hdr_linear(k)))
                ok = ok and e2.mean() < 0.03 and np.percentile(e2, 99) < 0.25
                col2 = f'{e2.mean():7.4f} / {np.percentile(e2, 99):.3f}'
            bad += not ok
            print(f'{name:9s} {label:13s} {"yes" if reads else "NO":9s} {e1.mean():7.4f} / {np.percentile(e1, 99):.3f} '
                  f'{col2}  {"" if ok else "NG"}')
print('OK' if bad == 0 else f'{bad} NG')
sys.exit(1 if bad else 0)
