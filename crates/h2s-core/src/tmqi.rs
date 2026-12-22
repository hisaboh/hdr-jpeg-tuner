//! TMQI (Yeganeh & Wang, "Objective Quality Assessment of Tone-Mapped Images", IEEE TIP 2013).
//! Used only to order SDR candidates (ADR 0009). Port of `proto/autoselect.py`.

use crate::color::{linear_to_srgb, luminance};
use crate::image::Rgb;
use rayon::prelude::*;

const A: f64 = 0.8012;
const ALPHA: f64 = 0.3046;
const BETA: f64 = 0.7088;
const SCALE_W: [f64; 5] = [0.0448, 0.2856, 0.3001, 0.2363, 0.1333];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Score {
    /// Overall quality: A * S^alpha + (1 - A) * N^beta.
    pub q: f64,
    /// Structural fidelity to the HDR.
    pub s: f64,
    /// Statistical naturalness of the SDR.
    pub n: f64,
}

/// HDR luminance prepared once and compared with many SDR candidates.
pub struct Reference {
    w: usize,
    h: usize,
    l: Vec<f64>,
}

impl Reference {
    pub fn new(hdr: &Rgb) -> Self {
        let y: Vec<f64> = (0..hdr.len()).map(|i| luminance([hdr.c[0][i], hdr.c[1][i], hdr.c[2][i]]) as f64).collect();
        let (lo, hi) = y.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &v| (a.min(v), b.max(v)));
        let k = (2f64.powi(32) - 1.0) / (hi - lo).max(1e-12);
        Self { w: hdr.w, h: hdr.h, l: y.iter().map(|v| (v - lo) * k).collect() }
    }

    /// Score a linear SDR image (same size as the reference).
    pub fn score(&self, sdr: &Rgb) -> Score {
        assert_eq!((sdr.w, sdr.h), (self.w, self.h));
        let ldr: Vec<f64> = (0..sdr.len())
            .map(|i| luminance([0, 1, 2].map(|c| linear_to_srgb(sdr.c[c][i]) * 255.0)) as f64)
            .collect();
        let s = structural_fidelity(Img { w: self.w, h: self.h, d: self.l.clone() }, Img { w: self.w, h: self.h, d: ldr.clone() });
        let n = naturalness(&Img { w: self.w, h: self.h, d: ldr });
        Score { q: A * s.powf(ALPHA) + (1.0 - A) * n.powf(BETA), s, n }
    }
}

struct Img {
    w: usize,
    h: usize,
    d: Vec<f64>,
}

#[inline]
fn reflect(i: isize, n: usize) -> usize {
    let n = n as isize;
    let mut i = i;
    while i < 0 || i >= n {
        i = if i < 0 { -i - 1 } else { 2 * n - 1 - i };
    }
    i as usize
}

/// scipy.ndimage.gaussian_filter(sigma=1.5, truncate=5/1.5, mode="reflect").
fn gauss(x: &Img) -> Img {
    const R: isize = 5;
    let mut k: Vec<f64> = (-R..=R).map(|i| (-(i * i) as f64 / (2.0 * 1.5 * 1.5)).exp()).collect();
    let s: f64 = k.iter().sum();
    k.iter_mut().for_each(|v| *v /= s);
    let (w, h) = (x.w, x.h);
    let mut tmp = vec![0.0; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let src = &x.d[y * w..(y + 1) * w];
        for (xx, o) in row.iter_mut().enumerate() {
            *o = (-R..=R).map(|j| k[(j + R) as usize] * src[reflect(xx as isize + j, w)]).sum();
        }
    });
    let mut out = vec![0.0; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for j in -R..=R {
            let sy = reflect(y as isize + j, h);
            let kv = k[(j + R) as usize];
            for (o, &v) in row.iter_mut().zip(&tmp[sy * w..(sy + 1) * w]) {
                *o += kv * v;
            }
        }
    });
    Img { w, h, d: out }
}

fn zip(a: &Img, b: &Img, f: impl Fn(f64, f64) -> f64 + Sync) -> Img {
    Img { w: a.w, h: a.h, d: a.d.par_iter().zip(&b.d).map(|(&x, &y)| f(x, y)).collect() }
}

fn norm_cdf(x: f64, mu: f64, sigma: f64) -> f64 {
    0.5 * erfc(-(x - mu) / (sigma * std::f64::consts::SQRT_2))
}

/// Complementary error function (Numerical Recipes erfcc, |error| < 1.2e-7).
fn erfc(x: f64) -> f64 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.5 * z);
    let r = t * (-z * z - 1.26551223
        + t * (1.00002368
            + t * (0.37409196
                + t * (0.09678418
                    + t * (-0.18628806 + t * (0.27886807 + t * (-1.13520398 + t * (1.48851587 + t * (-0.82215223 + t * 0.17087277)))))))))
        .exp();
    if x >= 0.0 { r } else { 2.0 - r }
}

fn s_local(hdr: &Img, ldr: &Img, sf: f64) -> f64 {
    const C1: f64 = 0.01;
    const C2: f64 = 10.0;
    let mu1 = gauss(hdr);
    let mu2 = gauss(ldr);
    let e11 = gauss(&zip(hdr, hdr, |a, _| a * a));
    let e22 = gauss(&zip(ldr, ldr, |a, _| a * a));
    let e12 = gauss(&zip(hdr, ldr, |a, b| a * b));
    let csf = 100.0 * 2.6 * (0.0192 + 0.114 * sf) * (-(0.114 * sf).powf(1.1)).exp();
    let u = 128.0 / (1.4 * csf);
    let sig = u / 3.0;
    let (w, h) = (hdr.w, hdr.h);
    if w <= 10 || h <= 10 {
        return 1e-6;
    }
    let total: f64 = (5..h - 5)
        .into_par_iter()
        .map(|y| {
            let mut acc = 0.0;
            for x in 5..w - 5 {
                let i = y * w + x;
                let s1 = (e11.d[i] - mu1.d[i] * mu1.d[i]).max(0.0).sqrt();
                let s2 = (e22.d[i] - mu2.d[i] * mu2.d[i]).max(0.0).sqrt();
                let s12 = e12.d[i] - mu1.d[i] * mu2.d[i];
                let p1 = norm_cdf(s1, u, sig);
                let p2 = norm_cdf(s2, u, sig);
                acc += ((2.0 * p1 * p2 + C1) / (p1 * p1 + p2 * p2 + C1)) * ((s12 + C2) / (s1 * s2 + C2));
            }
            acc
        })
        .sum();
    total / ((w - 10) * (h - 10)) as f64
}

/// uniform_filter(size=2, mode="reflect") followed by [::2, ::2].
fn down(x: &Img) -> Img {
    let (w2, h2) = (x.w.div_ceil(2), x.h.div_ceil(2));
    let at = |xx: isize, yy: isize| x.d[reflect(yy, x.h) * x.w + reflect(xx, x.w)];
    let d = (0..w2 * h2)
        .map(|i| {
            let (xx, yy) = ((2 * (i % w2)) as isize, (2 * (i / w2)) as isize);
            (at(xx - 1, yy - 1) + at(xx, yy - 1) + at(xx - 1, yy) + at(xx, yy)) / 4.0
        })
        .collect();
    Img { w: w2, h: h2, d }
}

fn structural_fidelity(mut hdr: Img, mut ldr: Img) -> f64 {
    let mut f = 32.0;
    let mut out = 1.0;
    for wgt in SCALE_W {
        f /= 2.0;
        out *= s_local(&hdr, &ldr, f).max(1e-6).powf(wgt);
        hdr = down(&hdr);
        ldr = down(&ldr);
    }
    out
}

fn naturalness(l: &Img) -> f64 {
    let (bw, bh) = (l.w / 11, l.h / 11);
    let mut sig_sum = 0.0;
    for by in 0..bh {
        for bx in 0..bw {
            let mut s = 0.0;
            let mut s2 = 0.0;
            for y in by * 11..by * 11 + 11 {
                for x in bx * 11..bx * 11 + 11 {
                    let v = l.d[y * l.w + x];
                    s += v;
                    s2 += v * v;
                }
            }
            let n = 121.0;
            sig_sum += ((s2 - s * s / n) / (n - 1.0)).max(0.0).sqrt();
        }
    }
    let sig = sig_sum / (bw * bh).max(1) as f64;
    let (a, b) = (4.4, 10.1);
    let mode = (a - 1.0) / (a + b - 2.0);
    let x = sig / 64.29;
    let pc = if x <= 0.0 || x >= 1.0 { 0.0 } else { (x / mode).powf(a - 1.0) * ((1.0 - x) / (1.0 - mode)).powf(b - 1.0) };
    let mean = l.d.iter().sum::<f64>() / l.d.len() as f64;
    let pb = (-(mean - 115.94).powi(2) / (2.0 * 27.99 * 27.99)).exp();
    pb * pc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn erfc_values() {
        assert!((erfc(0.0) - 1.0).abs() < 1e-7);
        assert!((erfc(1.0) - 0.157_299_207).abs() < 1e-6);
        assert!((erfc(-1.0) - 1.842_700_793).abs() < 1e-6);
    }
}
