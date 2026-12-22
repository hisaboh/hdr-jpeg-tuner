//! HDR -> SDR tone mapping (ADR 0006, 0012). Port of `proto/tmo.py`.
//!
//! Input: linear HDR (1.0 = SDR white, `peak` = 2^headroom). Output: linear SDR in [0, 1].

use crate::color::{linear_to_srgb, luminance, srgb_to_linear};
use crate::image::{guided_filter, laplacian, median, percentile, pyr_down, pyr_up, resize_area, resize_bilinear, Plane, Rgb};
use rayon::prelude::*;
use std::fmt;
use std::str::FromStr;

const EPS: f32 = 1e-6;
const MID_GRAY: f32 = 0.18;

/// Tone mapping methods offered to users (ADR 0012).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Method {
    /// Exposure fusion (Mertens 2007) of virtual exposures. "Natural".
    Mertens,
    /// BT.2390 EETF on max(RGB). "Subtle": keeps the camera look, recovers highlights.
    Bt2390,
    /// Base/detail split with a guided filter in log luminance. "Strong".
    Guided,
    /// Hable filmic curve on luminance. "Film-like".
    Hable,
    /// Extended Reinhard curve on luminance. "Soft".
    Reinhard,
    /// ACES filmic fit (Narkowicz 2015) per channel. "Cinematic".
    Aces,
    /// AgX (Blender): highlights go to white without hue shifts.
    Agx,
    /// Drago-like logarithmic curve on luminance. "Flat".
    Drago,
    /// Local Laplacian filter (Paris 2011 / Aubry 2014) in log luminance. "Local contrast".
    Llf,
    /// Hable curve + local contrast only in highlights (where the gain is high). Ultra HDR specific.
    GainMask,
}

impl Method {
    /// The candidates offered for each image (ADR 0006, 0017).
    pub const DEFAULTS: [Method; 10] = [
        Method::Mertens,
        Method::Bt2390,
        Method::Guided,
        Method::Hable,
        Method::Reinhard,
        Method::Aces,
        Method::Agx,
        Method::Drago,
        Method::Llf,
        Method::GainMask,
    ];
    pub fn id(self) -> &'static str {
        match self {
            Method::Mertens => "mertens",
            Method::Bt2390 => "bt2390",
            Method::Guided => "guided",
            Method::Hable => "hable",
            Method::Reinhard => "reinhard",
            Method::Aces => "aces",
            Method::Agx => "agx",
            Method::Drago => "drago",
            Method::Llf => "llf",
            Method::GainMask => "gainmask",
        }
    }
}

impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}

impl FromStr for Method {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Method::DEFAULTS.into_iter().find(|m| m.id() == s).ok_or_else(|| {
            let all: Vec<&str> = Method::DEFAULTS.iter().map(|m| m.id()).collect();
            format!("unknown method '{s}' ({})", all.join(", "))
        })
    }
}

pub fn tone_map(method: Method, hdr: &Rgb, peak: f32) -> Rgb {
    tone_map_masked(method, hdr, peak, None)
}

/// `gain_mask`: where the gain map lifts the image (0..1), used by [`Method::GainMask`]; without
/// it, the mask comes from the HDR luminance.
pub fn tone_map_masked(method: Method, hdr: &Rgb, peak: f32, mask: Option<&Plane>) -> Rgb {
    match method {
        Method::Mertens => mertens(hdr, peak),
        Method::Bt2390 => bt2390_maxrgb(hdr, peak),
        Method::Guided => guided(hdr, peak, 0.02, 0.05, 1.3),
        Method::Hable => lum_curve(hdr, normalized(hable, peak)),
        Method::Reinhard => lum_curve(hdr, normalized(move |x| x * (1.0 + x / (peak * peak)) / (1.0 + x), peak)),
        Method::Drago => lum_curve(hdr, normalized(move |x| x.ln_1p() / peak.ln_1p(), peak)),
        Method::Aces => {
            let f = normalized(aces, peak);
            hdr.map_px(|p| p.map(|v| f(v.max(0.0)).clamp(0.0, 1.0)))
        }
        Method::Agx => agx(hdr, peak),
        Method::Llf => llf(hdr, 0.8, 0.7, 0.6),
        Method::GainMask => gain_mask(hdr, peak, mask, 0.6, 0.03),
    }
}

/// A curve on luminance, colors kept by ratio.
fn lum_curve(hdr: &Rgb, f: impl Fn(f32) -> f32 + Sync) -> Rgb {
    let y = lum_plane(hdr);
    let yo = y.map(&f);
    reapply_color(hdr, &y, &yo, 1.0)
}

// --------------------------------------------------------------------------- curves

fn hable(x: f32) -> f32 {
    let (a, b, c, d, e, f) = (0.15, 0.50, 0.10, 0.20, 0.02, 0.30);
    ((x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f)) - e / f
}

fn aces(x: f32) -> f32 {
    let (a, b, c, d, e) = (2.51, 0.03, 2.43, 0.59, 0.14);
    ((x * (a * x + b)) / (x * (c * x + d) + e)).max(0.0)
}

/// g(x) = f(kx) / f(k peak), with k chosen so that g(0.18) = 0.18 (keep mid-gray, peak -> white).
pub fn normalized(curve: impl Fn(f32) -> f32 + Sync + Copy, peak: f32) -> impl Fn(f32) -> f32 + Sync {
    let g = move |k: f32, x: f32| curve(k * x) / curve(k * peak);
    let (mut lo, mut hi) = (1e-3f64, 1e3f64);
    for _ in 0..60 {
        let k = (lo * hi).sqrt();
        if g(k as f32, MID_GRAY) < MID_GRAY {
            lo = k
        } else {
            hi = k
        }
    }
    let k = (lo * hi).sqrt() as f32;
    let top = curve(k * peak);
    move |x: f32| curve(k * x) / top
}

const M1: f32 = 2610.0 / 16384.0;
const M2: f32 = 2523.0 / 4096.0 * 128.0;
const C1: f32 = 3424.0 / 4096.0;
const C2: f32 = 2413.0 / 4096.0 * 32.0;
const C3: f32 = 2392.0 / 4096.0 * 32.0;
const SDR_NITS: f32 = 100.0;

pub(crate) fn pq_encode(nits: f32) -> f32 {
    let y = (nits / 10000.0).max(0.0).powf(M1);
    ((C1 + C2 * y) / (1.0 + C3 * y)).powf(M2)
}

fn pq_decode(e: f32) -> f32 {
    let p = e.clamp(0.0, 1.0).powf(1.0 / M2);
    10000.0 * ((p - C1).max(0.0) / (C2 - C3 * p)).powf(1.0 / M1)
}

/// BT.2390 EETF mapping relative [0, peak] to [0, 1]; identity below the knee.
pub fn bt2390_curve(peak: f32) -> impl Fn(f32) -> f32 + Sync {
    let src_max = pq_encode(peak * SDR_NITS);
    let max_lum = pq_encode(SDR_NITS) / src_max;
    let ks = (1.5 * max_lum - 0.5).clamp(0.0, max_lum);
    move |x: f32| {
        let e = (pq_encode(x * SDR_NITS) / src_max).clamp(0.0, 1.0);
        let e2 = if e < ks {
            e
        } else {
            let t = (e - ks) / (1.0 - ks).max(EPS);
            let (t2, t3) = (t * t, t * t * t);
            (2.0 * t3 - 3.0 * t2 + 1.0) * ks + (t3 - 2.0 * t2 + t) * (1.0 - ks) + (-2.0 * t3 + 3.0 * t2) * max_lum
        };
        (pq_decode(e2 * src_max) / SDR_NITS).clamp(0.0, 1.0)
    }
}

// --------------------------------------------------------------------------- color handling

pub fn lum_plane(img: &Rgb) -> Plane {
    Plane {
        w: img.w,
        h: img.h,
        d: (0..img.len()).into_par_iter().map(|i| luminance([img.c[0][i], img.c[1][i], img.c[2][i]])).collect(),
    }
}

/// rgb_out = (rgb / Y_in)^sat * Y_out, then desaturate towards Y_out just enough to fit [0, 1].
pub fn reapply_color(hdr: &Rgb, y_in: &Plane, y_out: &Plane, sat: f32) -> Rgb {
    let mut out = Rgb::new(hdr.w, hdr.h);
    let [r, g, b] = &mut out.c;
    r.par_iter_mut().zip(g.par_iter_mut()).zip(b.par_iter_mut()).enumerate().for_each(|(i, ((r, g), b))| {
        let yi = y_in.d[i].max(EPS);
        let yo = y_out.d[i];
        let mut px = [0.0f32; 3];
        for c in 0..3 {
            let mut ratio = hdr.c[c][i].max(0.0) / yi;
            if sat != 1.0 {
                ratio = ratio.powf(sat);
            }
            px[c] = ratio * yo;
        }
        let [o0, o1, o2] = fit_gamut(px, yo);
        *r = o0;
        *g = o1;
        *b = o2;
    });
    out
}

#[inline]
fn fit_gamut(px: [f32; 3], y: f32) -> [f32; 3] {
    let y = y.clamp(0.0, 1.0);
    let mx = px[0].max(px[1]).max(px[2]);
    let t = if mx > 1.0 { ((1.0 - y) / (mx - y).max(EPS)).clamp(0.0, 1.0) } else { 1.0 };
    px.map(|v| (y + (v - y) * t).clamp(0.0, 1.0))
}

/// Roll off values above 1.0 with a BT.2390 shoulder instead of hard clipping.
fn soft_fit(y: &Plane) -> Plane {
    let top = percentile(&y.d, 99.9);
    if top > 1.0001 {
        let f = bt2390_curve(top);
        y.map(f)
    } else {
        y.map(|v| v.clamp(0.0, 1.0))
    }
}

// --------------------------------------------------------------------------- operators

pub fn bt2390_maxrgb(hdr: &Rgb, peak: f32) -> Rgb {
    let f = bt2390_curve(peak);
    hdr.map_px(|p| {
        let m = p[0].max(p[1]).max(p[2]);
        let r = f(m) / m.max(EPS);
        p.map(|v| (v * r).clamp(0.0, 1.0))
    })
}

pub fn guided(hdr: &Rgb, peak: f32, radius_frac: f32, eps: f32, detail: f32) -> Rgb {
    let y = lum_plane(hdr);
    let l = y.map(|v| v.max(1e-5).log2());
    let r = ((radius_frac * ((l.w * l.w + l.h * l.h) as f32).sqrt()) as usize).max(2);
    let base = guided_filter(&l, &l, r, eps);
    let curve = normalized(hable, peak);
    let y_out = Plane {
        w: l.w,
        h: l.h,
        d: (0..l.d.len())
            .into_par_iter()
            .map(|i| {
                let b = base.d[i];
                let bo = curve(b.exp2()).max(1e-6).log2();
                (bo + detail * (l.d[i] - b)).exp2()
            })
            .collect(),
    };
    reapply_color(hdr, &y, &soft_fit(&y_out), 1.0)
}

// ---- AgX (Troy Sobotka; polynomial fit by B. Wrensch). Linear in, linear out.

const AGX_IN: [[f32; 3]; 3] = [
    [0.842479062253094, 0.0423282422610123, 0.0423756549057051],
    [0.0784335999999992, 0.878468636469772, 0.0784336],
    [0.0792237451477643, 0.0791661274605434, 0.879142973793104],
];

fn mat_row(v: [f32; 3], m: &[[f32; 3]; 3]) -> [f32; 3] {
    // row vector times matrix (as numpy's v @ M)
    [0, 1, 2].map(|j| v[0] * m[0][j] + v[1] * m[1][j] + v[2] * m[2][j])
}

fn invert3(m: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let [[a, b, c], [d, e, f], [g, h, i]] = m.map(|r| r.map(f64::from));
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    let inv = [
        [e * i - f * h, c * h - b * i, b * f - c * e],
        [f * g - d * i, a * i - c * g, c * d - a * f],
        [d * h - e * g, b * g - a * h, a * e - b * d],
    ];
    inv.map(|r| r.map(|v| (v / det) as f32))
}

fn agx_raw(x: [f32; 3], out_m: &[[f32; 3]; 3]) -> [f32; 3] {
    let (lo, hi) = (-12.47393f32, 4.026069f32);
    let v = mat_row(x, &AGX_IN).map(|c| {
        let v = (c.max(1e-10).log2().clamp(lo, hi) - lo) / (hi - lo);
        let (v2, v4) = (v * v, v * v * v * v);
        15.5 * v4 * v2 - 40.14 * v4 * v + 31.96 * v4 - 6.868 * v2 * v + 0.4298 * v2 + 0.1191 * v - 0.00232
    });
    mat_row(v, out_m).map(|c| c.clamp(0.0, 1.0).powf(2.2))
}

/// AgX with an exposure chosen so that mid-gray stays at 0.18 and the peak maps to white.
pub fn agx(hdr: &Rgb, peak: f32) -> Rgb {
    let out_m = invert3(&AGX_IN);
    let g = |x: f32| agx_raw([x; 3], &out_m)[1];
    let (mut lo, mut hi) = (1e-3f64, 1e3f64);
    for _ in 0..60 {
        let k = (lo * hi).sqrt() as f32;
        if g(k * MID_GRAY) / g(k * peak) < MID_GRAY {
            lo = (lo * hi).sqrt()
        } else {
            hi = (lo * hi).sqrt()
        }
    }
    let k = (lo * hi).sqrt() as f32;
    let top = g(k * peak).max(EPS);
    hdr.map_px(|p| agx_raw(p.map(|v| v * k), &out_m).map(|v| (v / top).clamp(0.0, 1.0)))
}

// ---- Local Laplacian filter

/// Fast local Laplacian filter on a log image. sigma: detail threshold (stops); alpha < 1 boosts
/// detail; beta < 1 compresses large-scale contrast.
fn local_laplacian(l: &Plane, sigma: f32, alpha: f32, beta: f32, n_samples: usize) -> Plane {
    let levels = (((l.w.min(l.h) as f32).log2() as isize) - 3).max(1) as usize;
    let gin = gauss_pyr(l, levels);
    let mut out: Vec<Plane> = gin.iter().map(|g| Plane::new(g.w, g.h)).collect();
    let (lo, hi) = l.d.iter().fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
    let step = if n_samples > 1 { (hi - lo) / (n_samples - 1) as f32 } else { 1.0 };
    for k in 0..n_samples {
        let g = lo + step * k as f32;
        let remapped = l.map(|i| {
            let d = i - g;
            let ad = d.abs();
            let sd = d.signum();
            if ad <= sigma { g + sd * sigma * (ad / sigma).powf(alpha) } else { g + sd * (sigma + beta * (ad - sigma)) }
        });
        let lp = lap_pyr(&remapped, levels);
        drop(remapped);
        for lev in 0..levels {
            let gl = &gin[lev];
            out[lev].d.par_iter_mut().zip(&lp[lev].d).zip(&gl.d).for_each(|((o, &v), &gv)| {
                let w = (1.0 - (gv - g).abs() / step.max(EPS)).clamp(0.0, 1.0);
                *o += w * v;
            });
        }
    }
    let med = median(&l.d);
    out[levels] = gin[levels].map(|v| v * beta + (1.0 - beta) * med);
    let mut res = out.pop().unwrap();
    while let Some(lower) = out.pop() {
        let up = pyr_up(&res, lower.w, lower.h);
        res = lower.zip(&up, |a, b| a + b);
    }
    res
}

/// Local Laplacian on log2 luminance (filtered at most 1600 px, the change brought back to full
/// size with a guided upsampling), mid-gray kept, then a BT.2390 shoulder.
pub fn llf(hdr: &Rgb, sigma: f32, alpha: f32, beta: f32) -> Rgb {
    const MAX_SIDE: usize = 1600;
    let y = lum_plane(hdr);
    let l = y.map(|v| v.max(1e-5).log2());
    let s = (MAX_SIDE as f32 / l.w.max(l.h) as f32).min(1.0);
    let lo = if s < 1.0 {
        let (w, h) = (((l.w as f32 * s) as usize).max(1), ((l.h as f32 * s) as usize).max(1));
        let ls = resize_area(&l, w, h);
        let os = local_laplacian(&ls, sigma, alpha, beta, 12);
        let delta = resize_bilinear(&os.zip(&ls, |a, b| a - b), l.w, l.h);
        let delta = guided_filter(&l, &delta, 4, 0.01);
        l.zip(&delta, |a, b| a + b)
    } else {
        local_laplacian(&l, sigma, alpha, beta, 12)
    };
    let shift = median(&l.d) - median(&lo.d);
    let y_out = soft_fit(&lo.map(|v| (v + shift).exp2()));
    reapply_color(hdr, &y, &y_out, 1.0)
}

/// Hable curve, plus local contrast where the HDR is bright (the gain map's highlights).
pub fn gain_mask(hdr: &Rgb, peak: f32, mask: Option<&Plane>, clarity: f32, radius_frac: f32) -> Rgb {
    let y = lum_plane(hdr);
    let l = y.map(|v| v.max(1e-5).log2());
    let r = ((radius_frac * ((l.w * l.w + l.h * l.h) as f32).sqrt()) as usize).max(2);
    let base = guided_filter(&l, &l, r, 0.05);
    let curve = normalized(hable, peak);
    let lp = peak.max(1.0001).log2();
    let y_out = Plane {
        w: l.w,
        h: l.h,
        d: (0..l.d.len())
            .into_par_iter()
            .map(|i| {
                let m = mask.map_or_else(|| (l.d[i] / lp).clamp(0.0, 1.0), |p| p.d[i]);
                curve(y.d[i]) * (clarity * m * (l.d[i] - base.d[i])).exp2()
            })
            .collect(),
    };
    reapply_color(hdr, &y, &soft_fit(&y_out), 1.0)
}

/// Exposure fusion (OpenCV MergeMertens with weights 1/1/1) of virtual exposures 0, -h/2, -h EV.
pub fn mertens(hdr: &Rgb, peak: f32) -> Rgb {
    let h = peak.max(1.0).log2();
    let scales = [0.0f32, -h / 2.0, -h].map(f32::exp2);
    // Virtual exposures, display-encoded and quantized like an 8-bit camera JPEG. They are
    // regenerated on demand instead of being kept, to save memory at full resolution.
    let exposure = |i: usize| {
        let s = scales[i];
        hdr.map_px(|p| p.map(|v| (linear_to_srgb(v * s) * 255.0).floor() / 255.0))
    };
    let fused = exposure_fusion(scales.len(), exposure);
    fused.map_px(|p| p.map(|v| srgb_to_linear(v.clamp(0.0, 1.0))))
}

/// Mertens et al. 2007 exposure fusion (OpenCV MergeMertens, weights 1/1/1) of `count`
/// display-encoded images in [0, 1], produced by `image(i)` (called twice per image).
pub fn exposure_fusion(count: usize, image: impl Fn(usize) -> Rgb) -> Rgb {
    // pass 1: weights = contrast * saturation * well-exposedness
    let mut weights: Vec<Plane> = (0..count).map(|k| fusion_weight(&image(k))).collect();
    let (w, h) = (weights[0].w, weights[0].h);
    let n = w * h;
    let sum: Vec<f32> = (0..n).into_par_iter().map(|i| weights.iter().map(|wt| wt.d[i]).sum()).collect();
    for wt in &mut weights {
        wt.d.par_iter_mut().zip(&sum).for_each(|(v, s)| *v /= s);
    }
    drop(sum);

    // pass 2: blend Laplacian pyramids with Gaussian pyramids of the weights
    let levels = ((w.min(h) as f32).log2() as usize).max(1);
    let mut res: Vec<[Plane; 3]> = Vec::new();
    for (k, wt) in weights.into_iter().enumerate() {
        let wpyr = gauss_pyr(&wt, levels);
        drop(wt);
        let img = image(k);
        for c in 0..3 {
            let lp = lap_pyr(&img.plane(c), levels);
            for (lvl, (l, wl)) in lp.iter().zip(&wpyr).enumerate() {
                if res.len() <= lvl {
                    res.push([Plane::new(l.w, l.h), Plane::new(l.w, l.h), Plane::new(l.w, l.h)]);
                }
                res[lvl][c].d.par_iter_mut().zip(&l.d).zip(&wl.d).for_each(|((r, &a), &b)| *r += a * b);
            }
        }
    }
    // collapse
    let mut cur = res.pop().unwrap();
    while let Some(mut lower) = res.pop() {
        for c in 0..3 {
            let up = pyr_up(&cur[c], lower[c].w, lower[c].h);
            lower[c].d.par_iter_mut().zip(&up.d).for_each(|(a, b)| *a += b);
        }
        cur = lower;
    }
    let [r, g, b] = cur;
    Rgb::from_planes([r, g, b])
}

fn fusion_weight(img: &Rgb) -> Plane {
    let (w, h) = (img.w, img.h);
    let n = w * h;
    let gray = Plane {
        w,
        h,
        d: (0..n).into_par_iter().map(|i| 0.299 * img.c[0][i] + 0.587 * img.c[1][i] + 0.114 * img.c[2][i]).collect(),
    };
    let contrast = laplacian(&gray);
    drop(gray);
    Plane {
        w,
        h,
        d: (0..n)
            .into_par_iter()
            .map(|i| {
                let p = [img.c[0][i], img.c[1][i], img.c[2][i]];
                let mean = (p[0] + p[1] + p[2]) / 3.0;
                let sat = (p.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / 3.0).sqrt();
                let well: f32 = p.iter().map(|v| (-(v - 0.5) * (v - 0.5) / 0.08).exp()).product();
                contrast.d[i].abs() * sat * well + 1e-12
            })
            .collect(),
    }
}

fn gauss_pyr(p: &Plane, levels: usize) -> Vec<Plane> {
    let mut v = vec![p.clone()];
    for _ in 0..levels {
        let next = pyr_down(v.last().unwrap());
        v.push(next);
    }
    v
}

fn lap_pyr(p: &Plane, levels: usize) -> Vec<Plane> {
    let g = gauss_pyr(p, levels);
    let mut out = Vec::with_capacity(levels + 1);
    for i in 0..levels {
        let up = pyr_up(&g[i + 1], g[i].w, g[i].h);
        out.push(g[i].zip(&up, |a, b| a - b));
    }
    out.push(g[levels].clone());
    out
}

// --------------------------------------------------------------------------- SDR strength (ADR 0006)

const BLEND_EPS: f32 = 1.0 / 64.0;

/// Log-domain blend: t = 0 -> camera SDR, t = 1 -> tone mapped result, t > 1 extrapolates.
pub fn blend_strength(camera: &Rgb, tm: &Rgb, t: f32) -> Rgb {
    let mut out = Rgb::new(camera.w, camera.h);
    for c in 0..3 {
        out.c[c].par_iter_mut().zip(&camera.c[c]).zip(&tm.c[c]).for_each(|((o, &a), &b)| {
            let la = (a.max(0.0) + BLEND_EPS).log2();
            let lb = (b.max(0.0) + BLEND_EPS).log2();
            *o = ((la + t * (lb - la)).exp2() - BLEND_EPS).clamp(0.0, 1.0);
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_keeps_mid_gray_and_peak() {
        let f = normalized(hable, 4.0);
        assert!((f(0.18) - 0.18).abs() < 1e-3);
        assert!((f(4.0) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn bt2390_identity_below_knee() {
        let f = bt2390_curve(6.0);
        assert!((f(0.1) - 0.1).abs() < 1e-3);
        assert!((f(6.0) - 1.0).abs() < 1e-3);
        assert!(f(3.0) < 1.0);
    }

    #[test]
    fn blend_endpoints() {
        let mut a = Rgb::new(2, 1);
        let mut b = Rgb::new(2, 1);
        a.c[0] = vec![0.2, 0.5];
        b.c[0] = vec![0.4, 0.9];
        assert!((blend_strength(&a, &b, 0.0).c[0][1] - 0.5).abs() < 1e-5);
        assert!((blend_strength(&a, &b, 1.0).c[0][1] - 0.9).abs() < 1e-5);
    }
}
