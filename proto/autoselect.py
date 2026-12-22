"""Automatic SDR selection: score (method x SDR strength) candidates against the HDR with TMQI.

TMQI: H. Yeganeh and Z. Wang, "Objective Quality Assessment of Tone-Mapped Images",
IEEE TIP 2013. Q = a*S^alpha + (1-a)*N^beta
  S: multi-scale structural fidelity between HDR and SDR luminance
  N: statistical naturalness of the SDR (brightness / contrast priors)

usage: python proto/autoselect.py sample/hdr [--hdr-strength 1.0] [--size 1024] [-o out_auto]
"""
from __future__ import annotations

import argparse
import glob
import json
import os
import sys

import cv2
import numpy as np
from scipy import ndimage, stats

sys.path.insert(0, os.path.dirname(__file__))
import tmo  # noqa: E402
import uhdr  # noqa: E402
import uhdr_encode  # noqa: E402

A, ALPHA, BETA = 0.8012, 0.3046, 0.7088
SCALE_W = np.array([0.0448, 0.2856, 0.3001, 0.2363, 0.1333])
EPS = 1 / 64  # same as the viewer's SDR strength blend


# --------------------------------------------------------------------------- TMQI

def _gauss(x):
    return ndimage.gaussian_filter(x, 1.5, truncate=5 / 1.5, mode="reflect")


def _s_local(h, l, sf):
    C1, C2 = 0.01, 10.0
    mu1, mu2 = _gauss(h), _gauss(l)
    s1 = np.sqrt(np.maximum(_gauss(h * h) - mu1 * mu1, 0))
    s2 = np.sqrt(np.maximum(_gauss(l * l) - mu2 * mu2, 0))
    s12 = _gauss(h * l) - mu1 * mu2
    csf = 100 * 2.6 * (0.0192 + 0.114 * sf) * np.exp(-(0.114 * sf) ** 1.1)
    u = 128 / (1.4 * csf)
    sig = u / 3
    p1, p2 = stats.norm.cdf(s1, u, sig), stats.norm.cdf(s2, u, sig)
    m = ((2 * p1 * p2 + C1) / (p1 * p1 + p2 * p2 + C1)) * ((s12 + C2) / (s1 * s2 + C2))
    return float(m[5:-5, 5:-5].mean())


def _down(x):
    x = ndimage.uniform_filter(x, 2, mode="reflect")
    return x[::2, ::2]


def structural_fidelity(L_hdr, L_ldr):
    f, s = 32.0, []
    for _ in range(len(SCALE_W)):
        f /= 2
        s.append(max(_s_local(L_hdr, L_ldr, f), 1e-6))
        L_hdr, L_ldr = _down(L_hdr), _down(L_ldr)
    return float(np.prod(np.array(s) ** SCALE_W))


def naturalness(L_ldr):
    h, w = L_ldr.shape
    bh, bw = h // 11, w // 11
    blocks = L_ldr[:bh * 11, :bw * 11].reshape(bh, 11, bw, 11)
    sig = float(blocks.std(axis=(1, 3), ddof=1).mean())
    a, b = 4.4, 10.1
    mode = (a - 1) / (a + b - 2)
    pc = stats.beta.pdf(sig / 64.29, a, b) / stats.beta.pdf(mode, a, b)
    pb = stats.norm.pdf(L_ldr.mean(), 115.94, 27.99) / stats.norm.pdf(115.94, 115.94, 27.99)
    return float(pb * pc)


def tmqi(hdr_lin, sdr_lin):
    L_hdr = tmo.luminance(hdr_lin).astype(np.float64)
    L_hdr = (2.0 ** 32 - 1) / max(L_hdr.max() - L_hdr.min(), 1e-12) * (L_hdr - L_hdr.min())
    L_ldr = tmo.luminance(uhdr.linear_to_srgb(sdr_lin) * 255).astype(np.float64)  # Y of display values
    S, N = structural_fidelity(L_hdr, L_ldr), naturalness(L_ldr)
    return A * S ** ALPHA + (1 - A) * N ** BETA, S, N


# --------------------------------------------------------------------------- candidates

def blend(camera_lin, tm_lin, t):
    """SDR strength: log-domain blend, 0 = camera SDR, 1 = method result (same as the viewer)."""
    la, lb = np.log2(camera_lin + EPS), np.log2(tm_lin + EPS)
    return np.clip(np.exp2(la + t * (lb - la)) - EPS, 0, 1).astype(np.float32)


def candidates(img, hdr, peak, methods, strengths):
    cam = img.sdr_linear()
    yield "camera", 0.0, cam
    for m in methods:
        fn, params, _ = tmo.OPERATORS[m]
        res = fn(hdr, peak, **params)
        for t in strengths:
            yield m, t, blend(cam, res, t)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("inputs", nargs="+")
    ap.add_argument("-o", "--out", default="out_auto")
    ap.add_argument("--size", type=int, default=1024)
    ap.add_argument("--hdr-strength", type=float, default=1.0)
    ap.add_argument("--methods", default="bt2390,hable,agx,guided,llf,mertens")
    ap.add_argument("--strengths", default="0.25,0.5,0.75,1.0,1.25")
    args = ap.parse_args()
    from compare import downsize

    files = []
    for p in args.inputs:
        files += sorted(glob.glob(os.path.join(p, "*.[jJ][pP][gG]"))) if os.path.isdir(p) else [p]
    methods = args.methods.split(",")
    strengths = [float(v) for v in args.strengths.split(",")]
    os.makedirs(args.out, exist_ok=True)
    k = args.hdr_strength
    report = []
    for f in files:
        name = os.path.splitext(os.path.basename(f))[0]
        d = os.path.join(args.out, name)
        os.makedirs(d, exist_ok=True)
        img = downsize(uhdr.load(f), args.size)
        hdr = img.hdr_linear(k)
        peak = float(2 ** (img.meta.cap_max * k))
        # HDR reference for the viewer: Ultra HDR at the same size (camera SDR base + gain map for `hdr`)
        with open(os.path.join(d, "hdr.jpg"), "wb") as fp:
            fp.write(uhdr_encode.encode((img.sdr * 255 + 0.5).astype(np.uint8), hdr, img.meta.cap_max * k))
        rows = []
        for m, t, sdr in candidates(img, hdr, peak, methods, strengths):
            q, s, n = tmqi(hdr, sdr)
            cid = "camera" if m == "camera" else f"{m}_{round(t * 100)}"
            Image_save(os.path.join(d, f"{cid}.jpg"), sdr)
            rows.append({"id": cid, "method": m, "strength": t, "Q": q, "S": s, "N": n})
        rows.sort(key=lambda r: -r["Q"])
        report.append({"name": name, "hdr_strength": k, "headroom": round(img.meta.cap_max * k, 3), "ranking": rows})
        cam = next(r for r in rows if r["method"] == "camera")
        top = ", ".join(f"{r['method']} {round(r['strength'] * 100)}% (Q{r['Q']:.3f} S{r['S']:.3f} N{r['N']:.2f})"
                        for r in rows[:3])
        print(f"{name}  camera Q{cam['Q']:.3f} S{cam['S']:.3f} N{cam['N']:.2f} | top: {top}")
    with open(os.path.join(args.out, f"ranking_h{round(k * 100)}.json"), "w") as fp:
        json.dump(report, fp, ensure_ascii=False, indent=1)
    tpl = open(os.path.join(os.path.dirname(__file__), "rank_viewer.html"), encoding="utf-8").read()
    with open(os.path.join(args.out, "index.html"), "w", encoding="utf-8") as fp:
        fp.write(tpl.replace("/*REPORT*/null", json.dumps(report, ensure_ascii=False)))
    print(f"open {os.path.join(args.out, 'index.html')}")


def Image_save(path, lin):
    from PIL import Image
    Image.fromarray((uhdr.linear_to_srgb(lin) * 255 + 0.5).astype(np.uint8)).save(path, quality=92)


if __name__ == "__main__":
    main()
