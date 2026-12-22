"""Try similarity metrics (SDR candidate vs HDR) against the effects the user chose (ADR 0009).

Usage: .venv/bin/python proto/similarity_eval.py <photo folder>/hdr-jpeg-tuner.json   (needs out/ from compare.py)
"""
import json, sys, pathlib
import numpy as np, cv2
from PIL import Image
ROOT = pathlib.Path(__file__).resolve().parent.parent  # the repository
sys.path.insert(0, str(ROOT / 'proto'))
import uhdr
from tmo import luminance

choices = json.load(open(sys.argv[1]))['images']
METHODS = ['camera_sdr', 'mertens', 'bt2390', 'guided', 'hable', 'reinhard', 'aces', 'agx', 'drago', 'llf', 'gainmask']
SIDE = 800
W = 203.0  # SDR white in nits (BT.2408)

def pq(nits):
    m1, m2, c1, c2, c3 = 2610/16384, 2523/4096*128, 3424/4096, 2413/4096*32, 2392/4096*32
    y = np.clip(nits / 10000, 0, None) ** m1
    return ((c1 + c2 * y) / (1 + c3 * y)) ** m2

def small(img):
    h, w = img.shape[:2]; s = SIDE / max(h, w)
    return cv2.resize(img, (int(w * s), int(h * s)), interpolation=cv2.INTER_AREA)

def bands(x, n=5):
    out, cur = [], x
    for _ in range(n):
        d = cv2.pyrDown(cur); u = cv2.pyrUp(d, dstsize=(cur.shape[1], cur.shape[0]))
        out.append(cur - u); cur = d
    return out, cur

def oklab(rgb):
    M1 = np.array([[0.4122214708, 0.5363325363, 0.0514459929], [0.2119034982, 0.6806995451, 0.1073969566], [0.0883024619, 0.2817188376, 0.6299787005]])
    M2 = np.array([[0.2104542553, 0.7936177850, -0.0040720468], [1.9779984951, -2.4285922050, 0.4505937099], [0.0259040371, 0.7827717662, -0.8086757660]])
    lms = np.cbrt(np.clip(rgb @ M1.T, 0, None)); return lms @ M2.T

def metrics(hdr, sdr):
    yh, ys = luminance(hdr), luminance(sdr)
    eh, es = pq(yh * W), pq(ys * W)
    lh, ls = np.log2(np.maximum(yh, 1e-4)), np.log2(np.maximum(ys, 1e-4))
    bh, rh = bands(eh.astype(np.float32)); bs, rs = bands(es.astype(np.float32))
    lbh, _ = bands(lh.astype(np.float32)); lbs, _ = bands(ls.astype(np.float32))
    hi = yh > 1.0
    r = {}
    r['pq_abs'] = -np.mean(np.abs(eh - es))                                   # perceived brightness match
    r['pq_local'] = -np.mean([np.mean(np.abs(a - b)) for a, b in zip(bh, bs)])  # local contrast match (PQ)
    r['log_local'] = -np.mean([np.mean(np.abs(a - b)) for a, b in zip(lbh, lbs)])
    r['pq_local_hi'] = -np.mean([np.mean(np.abs(a - b)[cv2.resize(hi.astype(np.uint8), a.shape[::-1]) > 0]) if hi.any() else 0 for a, b in zip(bh, bs)])
    # contrast amount ratio per band (how much local contrast survives), 1 = same as HDR
    r['contrast_kept'] = -np.mean([abs(np.log2((np.std(b) + 1e-6) / (np.std(a) + 1e-6))) for a, b in zip(bh, bs)])
    # global tone shape: perceptual brightness after matching mean & spread (rank-like)
    zh = (eh - eh.mean()) / (eh.std() + 1e-6); zs = (es - es.mean()) / (es.std() + 1e-6)
    r['pq_shape'] = -np.mean(np.abs(zh - zs))
    # color: Oklab chroma relative to lightness, and hue
    oh, os_ = oklab(np.clip(hdr / max(np.percentile(yh, 99.5), 1), 0, None)), oklab(sdr)
    ch, cs = np.hypot(oh[..., 1], oh[..., 2]), np.hypot(os_[..., 1], os_[..., 2])
    r['chroma'] = -np.mean(np.abs(cs / (os_[..., 0] + 1e-3) - ch / (oh[..., 0] + 1e-3)))
    r['mean_bright'] = -abs(np.mean(es) - np.mean(eh))
    return r

results = {}
for name, e in choices.items():
    stem = name.split('.')[0]
    chosen = (e['method'] or 'camera').split('@')[0].replace('camera', 'camera_sdr')
    img = uhdr.load(str(ROOT / 'sample/hdr' / name))
    hdr = small(img.hdr_linear(e['hdr'] / 100))
    scores = {}
    for m in METHODS:
        s = np.asarray(Image.open(ROOT / 'out' / stem / f'{m}.jpg').convert('RGB'), np.float32) / 255
        s = uhdr.srgb_to_linear(cv2.resize(s, (hdr.shape[1], hdr.shape[0]), interpolation=cv2.INTER_AREA))
        scores[m] = metrics(hdr, s)
    results[stem] = (chosen, scores)

keys = list(next(iter(results.values()))[1]['mertens'].keys())
def rank_of(chosen, scores, f):
    order = sorted(scores, key=lambda m: -f(scores[m]))
    return order.index(chosen) + 1, order[0]
print('metric           mean rank   top1 hits   (11 candidates, random = 6.0)')
for k in keys:
    rs = [rank_of(c, sc, lambda d: d[k]) for c, sc in results.values()]
    print(f'{k:15s} {np.mean([r[0] for r in rs]):6.2f}     {sum(r[0] == 1 for r in rs):2d}/13    {[r[0] for r in rs]}')
# z-scored combos
def z(k):
    allv = {s: np.array([sc[m][k] for m in METHODS]) for s, (c, sc) in results.items()}
    return {s: dict(zip(METHODS, (v - v.mean()) / (v.std() + 1e-9))) for s, v in allv.items()}
Z = {k: z(k) for k in keys}
import itertools
best = []
for combo in itertools.combinations(keys, 2):
    rs = []
    for s, (c, sc) in results.items():
        tot = {m: sum(Z[k][s][m] for k in combo) for m in METHODS}
        rs.append(sorted(tot, key=lambda m: -tot[m]).index(c) + 1)
    best.append((np.mean(rs), combo, rs))
for mr, combo, rs in sorted(best)[:6]:
    print(f'{"+".join(combo):30s} {mr:5.2f}  {rs}')
json.dump({s: (c, sc) for s, (c, sc) in results.items()}, open(pathlib.Path(sys.argv[0]).parent / 'scores.json', 'w'), default=float)
