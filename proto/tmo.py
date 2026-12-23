"""HDR -> SDR tone mapping operators.

All operators take linear HDR in sRGB/Rec.709 primaries where 1.0 = SDR diffuse
white and `peak` = 2**headroom, and return linear SDR in [0, 1].
"""
from __future__ import annotations

from typing import Callable

import cv2
import numpy as np

import uhdr

EPS = 1e-6
MID_GRAY = 0.18
LUMA = np.array([0.2126, 0.7152, 0.0722], np.float32)


def luminance(rgb: np.ndarray) -> np.ndarray:
    return (rgb @ LUMA).astype(np.float32)


# --------------------------------------------------------------------------- curves
# scalar curves f(x) on linear values, before normalisation

def c_reinhard(x, peak):
    return x * (1 + x / (peak * peak)) / (1 + x)


def c_hable(x, peak):
    A, B, C, D, E, F = 0.15, 0.50, 0.10, 0.20, 0.02, 0.30
    f = lambda v: ((v * (A * v + C * B) + D * E) / (v * (A * v + B) + D * F)) - E / F
    return f(x)


def c_aces(x, peak):  # Narkowicz 2015 fit
    a, b, c, d, e = 2.51, 0.03, 2.43, 0.59, 0.14
    return np.clip((x * (a * x + b)) / (x * (c * x + d) + e), 0, None)


def c_log(x, peak):  # Drago-like logarithmic
    return np.log1p(x) / np.log1p(peak)


def normalized(curve: Callable, peak: float, anchor: bool = True):
    """Return g(x) = f(k x) / f(k peak) with k chosen so that g(0.18) = 0.18.

    This makes every curve keep mid-gray where the camera SDR put it and map the
    HDR peak to display white, so the operators are compared fairly.
    """
    def g_for(k):
        top = curve(np.float32(k * peak), peak)
        return lambda x: curve(k * x, peak) / top

    if not anchor:
        return g_for(1.0)
    lo, hi = 1e-3, 1e3
    for _ in range(60):  # bisection in log space
        k = np.sqrt(lo * hi)
        if g_for(k)(np.float32(MID_GRAY)) < MID_GRAY:
            lo = k
        else:
            hi = k
    return g_for(np.sqrt(lo * hi))


# ---- BT.2390 EETF (Hermite spline knee in PQ domain)
_M1, _M2 = 2610 / 16384, 2523 / 4096 * 128
_C1, _C2, _C3 = 3424 / 4096, 2413 / 4096 * 32, 2392 / 4096 * 32
SDR_NITS = 100.0


def pq_encode(nits):
    y = np.clip(nits / 10000.0, 0, None) ** _M1
    return ((_C1 + _C2 * y) / (1 + _C3 * y)) ** _M2


def pq_decode(e):
    p = np.clip(e, 0, 1) ** (1 / _M2)
    return 10000.0 * (np.clip(p - _C1, 0, None) / (_C2 - _C3 * p)) ** (1 / _M1)


def bt2390_curve(peak: float, knee_scale: float = 1.0):
    """EETF mapping relative [0, peak] to [0, 1]. Below the knee: identity."""
    src_max = pq_encode(peak * SDR_NITS)
    max_lum = pq_encode(SDR_NITS) / src_max
    ks = np.clip((1.5 * max_lum - 0.5) * knee_scale, 0, max_lum)

    def f(x):
        e = np.clip(pq_encode(np.asarray(x, np.float32) * SDR_NITS) / src_max, 0, 1)
        t = (e - ks) / max(1 - ks, EPS)
        t2, t3 = t * t, t * t * t
        p = ((2 * t3 - 3 * t2 + 1) * ks + (t3 - 2 * t2 + t) * (1 - ks)
             + (-2 * t3 + 3 * t2) * max_lum)
        e2 = np.where(e < ks, e, p)
        return np.clip(pq_decode(e2 * src_max) / SDR_NITS, 0, 1).astype(np.float32)
    return f


# --------------------------------------------------------------------------- color application

def fit_gamut(rgb: np.ndarray, y: np.ndarray) -> np.ndarray:
    """Desaturate towards luminance just enough to bring max(rgb) <= 1."""
    y = np.clip(y, 0, 1)[..., None]
    mx = rgb.max(-1, keepdims=True)
    t = np.where(mx > 1, (1 - y) / np.maximum(mx - y, EPS), 1.0)
    out = y + (rgb - y) * np.clip(t, 0, 1)
    return np.clip(out, 0, 1).astype(np.float32)


def apply_curve(hdr: np.ndarray, f: Callable, mode: str = "lum", sat: float = 1.0) -> np.ndarray:
    """mode: 'rgb' per channel / 'lum' luminance ratio / 'maxrgb' max channel ratio."""
    if mode == "rgb":
        return np.clip(f(hdr), 0, 1).astype(np.float32)
    if mode == "maxrgb":
        m = hdr.max(-1)
        r = f(m) / np.maximum(m, EPS)
        return np.clip(hdr * r[..., None], 0, 1).astype(np.float32)
    y = luminance(hdr)
    y_out = f(y)
    return reapply_color(hdr, y, y_out, sat)


def reapply_color(hdr, y_in, y_out, sat=1.0):
    """Mantiuk 2009 style colour: rgb_out = (rgb/Y)^s * Y_out, then gamut fit."""
    ratio = np.maximum(hdr, 0) / np.maximum(y_in, EPS)[..., None]
    if sat != 1.0:
        ratio = ratio ** sat
    return fit_gamut(ratio * y_out[..., None], y_out)


# --------------------------------------------------------------------------- AgX

_AGX_IN = np.array([[0.842479062253094, 0.0423282422610123, 0.0423756549057051],
                    [0.0784335999999992, 0.878468636469772, 0.0784336],
                    [0.0792237451477643, 0.0791661274605434, 0.879142973793104]], np.float32)
_AGX_OUT = np.linalg.inv(_AGX_IN).astype(np.float32)


def _agx_raw(x):
    """Minimal AgX (Troy Sobotka / polynomial fit by B. Wrensch). Linear in, linear out."""
    v = x @ _AGX_IN
    lo, hi = -12.47393, 4.026069
    v = (np.clip(np.log2(np.maximum(v, 1e-10)), lo, hi) - lo) / (hi - lo)
    v2 = v * v; v4 = v2 * v2
    v = (15.5 * v4 * v2 - 40.14 * v4 * v + 31.96 * v4 - 6.868 * v2 * v
         + 0.4298 * v2 + 0.1191 * v - 0.00232)
    v = v @ _AGX_OUT
    return np.clip(v, 0, 1) ** 2.2


# --------------------------------------------------------------------------- filters

def box(x, r):
    return cv2.boxFilter(x, -1, (2 * r + 1, 2 * r + 1), borderType=cv2.BORDER_REFLECT)


def guided_filter(I, p, r, eps):
    mI, mp = box(I, r), box(p, r)
    cov = box(I * p, r) - mI * mp
    var = box(I * I, r) - mI * mI
    a = cov / (var + eps)
    b = mp - a * mI
    return box(a, r) * I + box(b, r)


def local_laplacian(L, sigma=1.0, alpha=0.5, beta=0.3, levels=None, n_samples=12):
    """Fast local Laplacian filter (Paris et al. 2011 / Aubry 2014) on a 2D log image.

    sigma: edge/detail threshold (in log2 stops)
    alpha: <1 boosts detail, 1 keeps
    beta:  <1 compresses large-scale contrast (tone mapping)
    """
    h, w = L.shape
    if levels is None:
        levels = max(1, int(np.log2(min(h, w))) - 3)

    def gpyr(img):
        p = [img]
        for _ in range(levels):
            p.append(cv2.pyrDown(p[-1]))
        return p

    def lpyr(img):
        g = gpyr(img)
        return [g[i] - cv2.pyrUp(g[i + 1], dstsize=(g[i].shape[1], g[i].shape[0]))
                for i in range(levels)] + [g[-1]]

    gin = gpyr(L)
    out = [np.zeros_like(g) for g in gin]
    lo, hi = float(L.min()), float(L.max())
    samples = np.linspace(lo, hi, n_samples)
    step = samples[1] - samples[0] if n_samples > 1 else 1.0

    def remap(i, g):
        d = i - g
        ad = np.abs(d)
        sd = np.sign(d)
        detail = g + sd * sigma * (np.minimum(ad, sigma) / sigma) ** alpha
        edge = g + sd * (sigma + beta * (ad - sigma))
        return np.where(ad <= sigma, detail, edge).astype(np.float32)

    for g in samples:
        lp = lpyr(remap(L, np.float32(g)))
        for lev in range(levels):
            wgt = np.clip(1 - np.abs(gin[lev] - g) / step, 0, 1)
            out[lev] += wgt * lp[lev]
    out[levels] = gin[levels] * beta + (1 - beta) * float(np.median(L))  # residual: compressed too
    res = out[levels]
    for lev in range(levels - 1, -1, -1):
        res = cv2.pyrUp(res, dstsize=(out[lev].shape[1], out[lev].shape[0])) + out[lev]
    return res


# --------------------------------------------------------------------------- operators
# signature: op(hdr, peak, **params) -> linear sdr [0,1]

def soft_fit(y: np.ndarray, pct: float = 99.9) -> np.ndarray:
    """Roll off values above 1.0 with a BT.2390 shoulder instead of hard clipping."""
    top = float(np.percentile(y, pct))
    return bt2390_curve(top)(y) if top > 1.0001 else np.clip(y, 0, 1).astype(np.float32)


def op_linear_scale(hdr, peak, **_):
    """Naive: scale HDR peak down to 1.0 (everything darker)."""
    return np.clip(hdr / peak, 0, 1)


def op_clip(hdr, peak, **_):
    """Naive: hard clip at SDR white."""
    return fit_gamut(hdr, np.minimum(luminance(hdr), 1))


def op_reinhard(hdr, peak, mode="lum", sat=1.0, **_):
    return apply_curve(hdr, normalized(c_reinhard, peak), mode, sat)


def op_hable(hdr, peak, mode="lum", sat=1.0, **_):
    return apply_curve(hdr, normalized(c_hable, peak), mode, sat)


def op_aces(hdr, peak, mode="rgb", sat=1.0, **_):
    return apply_curve(hdr, normalized(c_aces, peak), mode, sat)


def op_drago(hdr, peak, mode="lum", sat=1.0, **_):
    return apply_curve(hdr, normalized(c_log, peak), mode, sat)


def op_bt2390(hdr, peak, mode="maxrgb", sat=1.0, knee=1.0, **_):
    return apply_curve(hdr, bt2390_curve(peak, knee), mode, sat)


def op_agx(hdr, peak, **_):
    f = lambda x: _agx_raw(np.repeat(np.asarray(x, np.float32)[..., None], 3, -1))[..., 0]
    # find exposure k so gray 0.18 stays 0.18 and peak maps to white
    lo, hi = 1e-3, 1e3
    top = lambda k: f(np.float32(k * peak))
    for _ in range(60):
        k = np.sqrt(lo * hi)
        if f(np.float32(k * MID_GRAY)) / top(k) < MID_GRAY:
            lo = k
        else:
            hi = k
    return np.clip(_agx_raw(hdr * k) / top(k), 0, 1).astype(np.float32)


def op_guided(hdr, peak, radius_frac=0.02, eps=0.05, detail=1.3, sat=1.0, base_curve="hable", **_):
    """Base/detail decomposition with a guided filter in log2 luminance."""
    y = luminance(hdr)
    L = np.log2(np.maximum(y, 1e-5)).astype(np.float32)
    r = max(2, int(radius_frac * np.hypot(*L.shape)))
    base = guided_filter(L, L, r, eps)
    det = L - base
    curve = bt2390_curve(peak) if base_curve == "bt2390" else normalized(c_hable, peak)
    base_out = np.log2(np.maximum(curve(np.exp2(base)), 1e-6))
    y_out = soft_fit(np.exp2(base_out + detail * det))
    return reapply_color(hdr, y, y_out, sat)


def op_llf(hdr, peak, sigma=0.8, alpha=0.7, beta=0.6, sat=1.0, max_side=1600, **_):
    """Local Laplacian filter on log2 luminance, then a BT.2390 shoulder."""
    y = luminance(hdr)
    L = np.log2(np.maximum(y, 1e-5)).astype(np.float32)
    h, w = L.shape
    s = min(1.0, max_side / max(h, w))
    if s < 1:  # filter at reduced size, then apply the change as a smooth-ish gain
        Ls = cv2.resize(L, (int(w * s), int(h * s)), interpolation=cv2.INTER_AREA)
        Os = local_laplacian(Ls, sigma, alpha, beta)
        delta = cv2.resize(Os - Ls, (w, h), interpolation=cv2.INTER_LINEAR)
        # recover fine detail lost by resizing: guided upsampling of the delta
        delta = guided_filter(L, delta.astype(np.float32), 4, 0.01)
        Lo = L + delta
    else:
        Lo = local_laplacian(L, sigma, alpha, beta)
    # keep mid-gray anchored: shift so the median matches the input median
    Lo = Lo - np.median(Lo) + np.median(L)
    y_out = soft_fit(np.exp2(Lo))
    return reapply_color(hdr, y, y_out, sat)


def op_mertens(hdr, peak, evs=None, **_):
    """Exposure fusion of virtual exposures generated from the HDR."""
    from uhdr import linear_to_srgb
    h = np.log2(peak)
    evs = evs or [0.0, -h / 2, -h]
    imgs = [(linear_to_srgb(np.clip(hdr * 2.0 ** ev, 0, 1)) * 255).astype(np.uint8) for ev in evs]
    m = cv2.createMergeMertens(1.0, 1.0, 1.0)
    fused = m.process(imgs)
    fused = np.clip(fused, 0, 1)
    from uhdr import srgb_to_linear
    return srgb_to_linear(fused)


def op_gainmask(hdr, peak, gain_mask=None, clarity=0.6, radius_frac=0.03, **_):
    """Ultra-HDR specific: Hable curve + local contrast only where the gain map is high."""
    y = luminance(hdr)
    L = np.log2(np.maximum(y, 1e-5)).astype(np.float32)
    r = max(2, int(radius_frac * np.hypot(*L.shape)))
    base = guided_filter(L, L, r, 0.05)
    m = gain_mask if gain_mask is not None else np.clip(L / np.log2(peak), 0, 1)
    y_tm = normalized(c_hable, peak)(y)
    y_out = soft_fit(y_tm * np.exp2(clarity * m * (L - base)))
    return reapply_color(hdr, y, y_out.astype(np.float32))


# Shadow curve that brings the camera SDR of a Sigma BF closer to the original Sigma fp.
# sRGB code values (0..255), in -> out. Rough estimate from three published fp vs BF / fp II
# comparisons: the BF lifts the shadows just above black, midtones and highlights match.
FP_SHADOW_KNOTS = ((0, 27, 42, 64, 87, 118, 255), (0, 20, 34, 53, 78, 118, 255))


def _monotone_lut(xs, ys, n=4096):
    """Fritsch-Butland monotone cubic through the knots, sampled on 0..1."""
    x, y = np.asarray(xs, np.float64) / 255, np.asarray(ys, np.float64) / 255
    h, d = np.diff(x), np.diff(y) / np.diff(x)
    w1, w2 = 2 * h[1:] + h[:-1], h[1:] + 2 * h[:-1]
    m = np.concatenate([[d[0]], (w1 + w2) / (w1 / d[:-1] + w2 / d[1:]), [d[-1]]])
    m[-2] = d[-1]  # the last segment is a straight line (identity for FP_SHADOW_KNOTS)
    t = np.linspace(0, 1, n)
    k = np.clip(np.searchsorted(x, t, side="right") - 1, 0, len(h) - 1)
    u = (t - x[k]) / h[k]
    return t, (y[k] * (1 + 2 * u) * (1 - u) ** 2 + m[k] * h[k] * u * (1 - u) ** 2
               + y[k + 1] * u * u * (3 - 2 * u) + m[k + 1] * h[k] * u * u * (u - 1))


def _shadow_curve(y, strength=1.0):
    e = uhdr.linear_to_srgb(y)
    t, lut = _monotone_lut(*FP_SHADOW_KNOTS)
    return uhdr.srgb_to_linear(e + strength * (np.interp(e, t, lut).astype(np.float32) - e))


def _smoothstep(x, a, b):
    u = np.clip((x - a) / (b - a), 0, 1)
    return u * u * (3 - 2 * u)


def _lstar(y):
    return np.where(y > 0.008856, 116 * np.cbrt(y) - 16, 903.3 * y).astype(np.float32)


def _shadow_strength(L):
    """1 .. 0.2: weaker when the photo already has deep shadows."""
    return 1 - 0.8 * float(_smoothstep(float((L < 5).mean()), 0.05, 0.27))


def op_fp_shadow(hdr, peak, sdr=None, **_):
    """Tighten the shadows of the camera SDR (linear). Works on `sdr`, not on the HDR."""
    y = luminance(sdr)
    return reapply_color(sdr, y, _shadow_curve(y))


def op_clear(hdr, peak, sdr=None, detail=0.6, radius_frac=0.03, white=97.0, max_white_ev=0.0, **_):
    """fp_shadow (weaker when the shadows are already deep) + highlight contrast from the gain map.

    Highlights get back `detail` x the local variation of the gain, i.e. the contrast the camera
    moved out of the SDR; the overall gain is left out, so they are not brightened as a whole.
    If the brightest parts stop short of `white` (L*), they are lifted by up to max_white_ev.
    """
    y = luminance(sdr)
    L = _lstar(y)
    y1 = _shadow_curve(y, _shadow_strength(L))
    g = np.log2((luminance(hdr) + 1 / 64) / (y + 1 / 64)).astype(np.float32)
    r = max(2, int(radius_frac * np.hypot(*g.shape)))
    # Usually the camera compresses highlights only. When the midtones are compressed too (a bright
    # subject on black, exposed for the highlights), restore those as well, across strong edges.
    mid = (L > 30) & (L < 50)
    wide = float(_smoothstep(np.median(g[mid]), 0.45, 0.9)) if mid.mean() > 0.005 else 0.0
    mask = _smoothstep(L, 45, 65)
    mask = mask + wide * np.maximum(_smoothstep(g, 0.3, 0.9) - mask, 0)
    ev = detail * mask * (g - guided_filter(g, g, r, 0.05 + 0.45 * wide))
    top = np.percentile(y, 99.5)
    ev += np.clip(np.log2(((white + 16) / 116) ** 3 / max(top, EPS)), 0, max_white_ev) * _smoothstep(L, 55, 85)
    ev = np.where(ev > 0, ev * (1 - _smoothstep(L, 90, 99)), ev)  # keep near-white tones off pure white
    y2 = y1 * np.exp2(ev)
    room = np.maximum(1 - y1, 1e-3)  # roll off into white instead of clipping
    y2 = np.where(ev > 0, y1 + room * (1 - np.exp(-np.maximum(y2 - y1, 0) / room)), y2)
    return reapply_color(sdr, y, y2.astype(np.float32))


OPERATORS: dict[str, tuple[Callable, dict, str]] = {
    "linear_scale": (op_linear_scale, {}, "HDRを単純に 1/peak 倍（基準）"),
    "clip": (op_clip, {}, "HDRをSDR白で単純クリップ（基準）"),
    "reinhard": (op_reinhard, {}, "Reinhard extended / 輝度"),
    "drago": (op_drago, {}, "対数カーブ (Drago風) / 輝度"),
    "hable": (op_hable, {}, "Hable filmic / 輝度"),
    "hable_rgb": (op_hable, {"mode": "rgb"}, "Hable filmic / RGB各ch"),
    "aces": (op_aces, {}, "ACES (Narkowicz) / RGB各ch"),
    "agx": (op_agx, {}, "AgX"),
    "bt2390": (op_bt2390, {}, "BT.2390 EETF / maxRGB"),
    "guided": (op_guided, {}, "Guided filter ベース/ディテール分離"),
    "guided_strong": (op_guided, {"detail": 1.6, "radius_frac": 0.04}, "Guided filter (強)"),
    "llf": (op_llf, {}, "Local Laplacian Filter"),
    "mertens": (op_mertens, {}, "露出合成 (Mertens)"),
    "gainmask": (op_gainmask, {}, "ゲインマップをマスクに局所コントラスト"),
    "fp_shadow": (op_fp_shadow, {}, "カメラのSDRの暗部を fp 風に締める"),
    "clear": (op_clear, {}, "fp 風の暗部 ＋ ゲインマップで明部のコントラストを戻す"),
    "clear_white": (op_clear, {"max_white_ev": 0.35}, "clear ＋ 白の持ち上げ"),
}
