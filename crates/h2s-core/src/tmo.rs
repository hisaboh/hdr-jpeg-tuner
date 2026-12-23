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
    /// Camera SDR with tighter shadows, like the JPEGs of the original Sigma fp. "fp style".
    FpShadow,
    /// Camera SDR with tighter shadows and the highlight contrast the camera moved into the gain
    /// map. "Crisp": stays closest to the camera's own rendering. Ultra HDR specific.
    Clear,
}

impl Method {
    /// The candidates offered for each image (ADR 0006, 0017).
    pub const DEFAULTS: [Method; 12] = [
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
        Method::FpShadow,
        Method::Clear,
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
            Method::FpShadow => "fp_shadow",
            Method::Clear => "clear",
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
    tone_map_with(method, hdr, peak, None, None)
}

/// `mask`: where the gain map lifts the image (0..1), used by [`Method::GainMask`]; without it, the
/// mask comes from the HDR luminance. `camera`: the linear camera SDR, the starting point of
/// [`Method::FpShadow`] and [`Method::Clear`]; without it, the HDR clipped at SDR white stands in.
pub fn tone_map_with(method: Method, hdr: &Rgb, peak: f32, mask: Option<&Plane>, camera: Option<&Rgb>) -> Rgb {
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
        Method::FpShadow | Method::Clear => {
            let clipped;
            let sdr = match camera {
                Some(sdr) => sdr,
                None => {
                    clipped = hdr.map_px(|p| p.map(|v| v.clamp(0.0, 1.0)));
                    &clipped
                }
            };
            if method == Method::Clear { clear(hdr, sdr, 0.6, 0.03) } else { fp_shadow(sdr) }
        }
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

// ---- fp style / Clear: camera SDR + shadow curve + highlight contrast from the gain map

/// Shadow curve on sRGB code values (in, out). The camera lifts the tones just above black; this
/// puts them back. Identity from 118 up. Estimated from published photo pairs (ADR 0012).
const SHADOW_KNOTS: [(f32, f32); 7] =
    [(0.0, 0.0), (27.0, 20.0), (42.0, 34.0), (64.0, 53.0), (87.0, 78.0), (118.0, 118.0), (255.0, 255.0)];

/// Monotone cubic (Fritsch-Butland) through [`SHADOW_KNOTS`], on display-encoded values in 0..1.
fn shadow_curve() -> impl Fn(f32) -> f32 + Sync {
    const N: usize = SHADOW_KNOTS.len();
    let p = SHADOW_KNOTS.map(|(x, y)| (x / 255.0, y / 255.0));
    let h = |k: usize| p[k + 1].0 - p[k].0;
    let d = |k: usize| (p[k + 1].1 - p[k].1) / h(k);
    let slopes: [f32; N] = std::array::from_fn(|k| match k {
        0 => d(0),
        _ if k >= N - 2 => d(N - 2), // the last segment is a straight line
        _ => {
            let (w1, w2) = (2.0 * h(k) + h(k - 1), h(k) + 2.0 * h(k - 1));
            (w1 + w2) / (w1 / d(k - 1) + w2 / d(k))
        }
    });
    move |e: f32| {
        let k = p[1..N - 1].iter().take_while(|q| e >= q.0).count();
        let h = p[k + 1].0 - p[k].0;
        let u = ((e - p[k].0) / h).clamp(0.0, 1.0);
        let v = 1.0 - u;
        p[k].1 * (1.0 + 2.0 * u) * v * v
            + slopes[k] * h * u * v * v
            + p[k + 1].1 * u * u * (3.0 - 2.0 * u)
            - slopes[k + 1] * h * u * u * v
    }
}

fn smoothstep(x: f32, a: f32, b: f32) -> f32 {
    let u = ((x - a) / (b - a)).clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

/// CIE L* (0..100) of linear luminance.
fn lstar(y: f32) -> f32 {
    if y > 0.008856 { 116.0 * y.cbrt() - 16.0 } else { 903.3 * y }
}

/// Strength (1 .. 0.2) of the shadow curve: weaker when the photo already has deep shadows.
fn shadow_strength(l: &Plane) -> f32 {
    let deep = l.d.par_iter().filter(|&&v| v < 5.0).count() as f32 / l.d.len() as f32;
    1.0 - 0.8 * smoothstep(deep, 0.05, 0.27)
}

/// The camera SDR with its lifted shadows tightened; midtones and highlights are untouched.
pub fn fp_shadow(sdr: &Rgb) -> Rgb {
    let y = lum_plane(sdr);
    let curve = shadow_curve();
    let y_out = y.map(|v| srgb_to_linear(curve(linear_to_srgb(v))));
    reapply_color(sdr, &y, &y_out, 1.0)
}

/// The camera SDR with
/// - its lifted shadows tightened, less so when the photo already has deep shadows, and
/// - `detail` x the local variation of the gain put back into the highlights: the contrast the
///   camera moved out of the SDR. The overall gain is left out, so they do not get brighter as a whole.
///
/// Usually the camera compresses highlights only. When the midtones are compressed too (a bright
/// subject on black, exposed for the highlights), they are restored as well, across strong edges.
pub fn clear(hdr: &Rgb, sdr: &Rgb, detail: f32, radius_frac: f32) -> Rgb {
    const OFFSET: f32 = 1.0 / 64.0;
    let y = lum_plane(sdr);
    let n = y.d.len();
    let l = y.map(lstar);
    let shadow = shadow_strength(&l);

    let g = lum_plane(hdr).zip(&y, |h, y| ((h + OFFSET) / (y + OFFSET)).log2());
    let mid: Vec<f32> = l.d.iter().zip(&g.d).filter(|(&l, _)| l > 30.0 && l < 50.0).map(|(_, &g)| g).collect();
    let wide = if mid.len() as f32 > 0.005 * n as f32 { smoothstep(median(&mid), 0.45, 0.9) } else { 0.0 };
    drop(mid);
    let r = ((radius_frac * ((y.w * y.w + y.h * y.h) as f32).sqrt()) as usize).max(2);
    let base = guided_filter(&g, &g, r, 0.05 + 0.45 * wide);

    let curve = shadow_curve();
    let y_out = Plane {
        w: y.w,
        h: y.h,
        d: (0..n)
            .into_par_iter()
            .map(|i| {
                let e = linear_to_srgb(y.d[i]);
                let y1 = srgb_to_linear(e + shadow * (curve(e) - e));
                let (l, g) = (l.d[i], g.d[i]);
                let mask = smoothstep(l, 45.0, 65.0);
                let mask = mask + wide * (smoothstep(g, 0.3, 0.9) - mask).max(0.0);
                let ev = detail * mask * (g - base.d[i]);
                if ev > 0.0 {
                    // near-white tones stay off pure white; the rest rolls off into it
                    let up = y1 * ((ev * (1.0 - smoothstep(l, 90.0, 99.0))).exp2() - 1.0);
                    let room = (1.0 - y1).max(1e-3);
                    y1 + room * (1.0 - (-up / room).exp())
                } else {
                    y1 * ev.exp2()
                }
            })
            .collect(),
    };
    reapply_color(sdr, &y, &y_out, 1.0)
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

#[inline]
fn blend(a: f32, b: f32, t: f32) -> f32 {
    let la = (a.max(0.0) + BLEND_EPS).log2();
    let lb = (b.max(0.0) + BLEND_EPS).log2();
    ((la + t * (lb - la)).exp2() - BLEND_EPS).clamp(0.0, 1.0)
}

/// Log-domain blend: t = 0 -> camera SDR, t = 1 -> tone mapped result, t > 1 extrapolates.
pub fn blend_strength(camera: &Rgb, tm: &Rgb, t: f32) -> Rgb {
    let mut out = Rgb::new(camera.w, camera.h);
    for c in 0..3 {
        out.c[c].par_iter_mut().zip(&camera.c[c]).zip(&tm.c[c]).for_each(|((o, &a), &b)| {
            *o = blend(a, b, t);
        });
    }
    out
}

/// Share of pixels an effect at strength t loses: turned black or white though the camera SDR
/// still shows something there. (black, white)
fn lost_tones(camera: &Rgb, tm: &Rgb, t: f32) -> (f32, f32) {
    let (black, white) = (srgb_to_linear(4.0 / 255.0), srgb_to_linear(252.0 / 255.0));
    let state = |p: [f32; 3]| (p.iter().all(|&v| v < black), p.iter().all(|&v| v >= white));
    let (b, w) = (0..camera.len())
        .into_par_iter()
        .map(|i| {
            let px = |img: &Rgb| [img.c[0][i], img.c[1][i], img.c[2][i]];
            let (a, b) = (px(camera), px(tm));
            let (b0, w0) = state(a);
            let (b1, w1) = state(std::array::from_fn(|c| blend(a[c], b[c], t)));
            ((b1 && !b0) as usize, (w1 && !w0) as usize)
        })
        .reduce(|| (0, 0), |x, y| (x.0 + y.0, x.1 + y.1));
    let n = camera.len().max(1) as f32;
    (b as f32 / n, w as f32 / n)
}

/// Automatic effect strength in % (ADR 0006): the strongest one up to 100, in steps of 5, that
/// turns no more than 2 % of the photo black and no more than 2 % white. At least 5 (0 = no effect).
pub fn auto_strength(camera: &Rgb, tm: &Rgb) -> u32 {
    const LIMIT: f32 = 0.02;
    (1..=20u32)
        .rev()
        .map(|i| i * 5)
        .find(|&p| {
            let (b, w) = lost_tones(camera, tm, p as f32 / 100.0);
            b <= LIMIT && w <= LIMIT
        })
        .unwrap_or(5)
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
    fn shadow_curve_passes_knots_and_is_monotone() {
        let f = shadow_curve();
        for (x, y) in SHADOW_KNOTS {
            assert!((f(x / 255.0) * 255.0 - y).abs() < 1e-3, "{x} -> {}", f(x / 255.0) * 255.0);
        }
        let v: Vec<f32> = (0..=1000).map(|i| f(i as f32 / 1000.0)).collect();
        assert!(v.windows(2).all(|w| w[1] > w[0]));
        assert!((f(0.7) - 0.7).abs() < 1e-6, "identity above the shadows");
    }

    #[test]
    fn clear_without_gain_only_touches_shadows() {
        // no gain map effect: bright tones stay, shadows get darker, black stays black
        let mut a = Rgb::new(64, 64);
        for c in 0..3 {
            a.c[c] = (0..64 * 64).map(|i| srgb_to_linear((i % 64) as f32 / 63.0)).collect();
        }
        let o = clear(&a, &a, 0.6, 0.03);
        let f = fp_shadow(&a);
        // fp style always applies the whole curve; Clear holds back when there are deep shadows
        assert!(o.c[0].iter().zip(&f.c[0]).all(|(x, y)| *y <= x + 1e-6));
        assert!(f.c[0][8] < a.c[0][8]);
        for i in 0..64 {
            let (x, y) = (linear_to_srgb(a.c[0][i]), linear_to_srgb(o.c[0][i]));
            if x > 118.0 / 255.0 {
                assert!((x - y).abs() < 1e-3, "{x} -> {y}");
            } else {
                assert!(y <= x + 1e-6, "{x} -> {y}");
            }
        }
        assert!(o.c[0][8] < a.c[0][8]);
        assert_eq!(o.c[0][0], 0.0);
    }

    #[test]
    fn auto_strength_limits_lost_tones() {
        let gray = |v: Vec<f32>| {
            let mut i = Rgb::new(v.len(), 1);
            i.c = [v.clone(), v.clone(), v];
            i
        };
        let camera = gray((0..100).map(|i| if i < 10 { 0.01 } else { 0.4 }).collect());
        assert_eq!(auto_strength(&camera, &camera), 100, "nothing lost");
        // 10 % of the pixels go black at 100 %: weakened, but not to nothing
        let crushed = gray((0..100).map(|i| if i < 10 { 0.0 } else { 0.4 }).collect());
        let t = auto_strength(&camera, &crushed);
        assert!((5..100).contains(&t), "{t}");
        assert!(lost_tones(&camera, &crushed, t as f32 / 100.0).0 <= 0.02);
        assert!(lost_tones(&camera, &crushed, (t + 5) as f32 / 100.0).0 > 0.02);
        // the same towards white
        let blown = gray((0..100).map(|i| if i < 10 { 0.01 } else { 1.0 }).collect());
        assert!((5..100).contains(&auto_strength(&camera, &blown)));
        // black already in the camera SDR does not count
        let dark = gray(vec![0.0; 100]);
        assert_eq!(auto_strength(&dark, &dark), 100);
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
