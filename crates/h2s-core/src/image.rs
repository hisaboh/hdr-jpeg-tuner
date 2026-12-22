//! Planar f32 images and the filters the tone mappers need (OpenCV-compatible where it matters).

use rayon::prelude::*;

/// Single-channel f32 image.
#[derive(Clone, Debug)]
pub struct Plane {
    pub w: usize,
    pub h: usize,
    pub d: Vec<f32>,
}

/// Planar 3-channel f32 image (linear RGB unless stated otherwise).
#[derive(Clone, Debug)]
pub struct Rgb {
    pub w: usize,
    pub h: usize,
    pub c: [Vec<f32>; 3],
}

impl Plane {
    pub fn new(w: usize, h: usize) -> Self {
        Self { w, h, d: vec![0.0; w * h] }
    }
    pub fn filled(w: usize, h: usize, v: f32) -> Self {
        Self { w, h, d: vec![v; w * h] }
    }
    pub fn map(&self, f: impl Fn(f32) -> f32 + Sync) -> Self {
        Self { w: self.w, h: self.h, d: self.d.par_iter().map(|&v| f(v)).collect() }
    }
    pub fn zip(&self, o: &Plane, f: impl Fn(f32, f32) -> f32 + Sync) -> Self {
        assert_eq!((self.w, self.h), (o.w, o.h));
        Self { w: self.w, h: self.h, d: self.d.par_iter().zip(&o.d).map(|(&a, &b)| f(a, b)).collect() }
    }
    #[inline]
    pub fn at(&self, x: usize, y: usize) -> f32 {
        self.d[y * self.w + x]
    }
}

impl Rgb {
    pub fn new(w: usize, h: usize) -> Self {
        Self { w, h, c: [vec![0.0; w * h], vec![0.0; w * h], vec![0.0; w * h]] }
    }
    pub fn from_planes(p: [Plane; 3]) -> Self {
        let [r, g, b] = p;
        Self { w: r.w, h: r.h, c: [r.d, g.d, b.d] }
    }
    pub fn plane(&self, i: usize) -> Plane {
        Plane { w: self.w, h: self.h, d: self.c[i].clone() }
    }
    pub fn len(&self) -> usize {
        self.w * self.h
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Apply a per-pixel function on (r, g, b).
    pub fn map_px(&self, f: impl Fn([f32; 3]) -> [f32; 3] + Sync) -> Self {
        let n = self.len();
        let mut out = Rgb::new(self.w, self.h);
        let [r, g, b] = &mut out.c;
        r.par_iter_mut().zip(g.par_iter_mut()).zip(b.par_iter_mut()).enumerate().for_each(|(i, ((r, g), b))| {
            let v = f([self.c[0][i], self.c[1][i], self.c[2][i]]);
            *r = v[0];
            *g = v[1];
            *b = v[2];
        });
        debug_assert_eq!(out.len(), n);
        out
    }
    pub fn map_planes(&self, f: impl Fn(&Plane) -> Plane + Sync) -> Self {
        let p: Vec<Plane> = (0..3).into_par_iter().map(|i| f(&self.plane(i))).collect();
        let mut it = p.into_iter();
        Self::from_planes([it.next().unwrap(), it.next().unwrap(), it.next().unwrap()])
    }
}

// --------------------------------------------------------------------------- borders

#[inline]
fn reflect101(i: isize, n: usize) -> usize {
    let n = n as isize;
    if n == 1 {
        return 0;
    }
    let mut i = i;
    while i < 0 || i >= n {
        i = if i < 0 { -i } else { 2 * n - 2 - i };
    }
    i as usize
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

// --------------------------------------------------------------------------- separable filters

/// Separable convolution with a symmetric odd kernel, BORDER_REFLECT_101.
pub fn sep_filter(p: &Plane, k: &[f32]) -> Plane {
    let r = (k.len() / 2) as isize;
    let (w, h) = (p.w, p.h);
    let mut tmp = vec![0.0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let src = &p.d[y * w..(y + 1) * w];
        for (x, o) in row.iter_mut().enumerate() {
            let mut s = 0.0;
            for (j, &kv) in k.iter().enumerate() {
                s += kv * src[reflect101(x as isize + j as isize - r, w)];
            }
            *o = s;
        }
    });
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (j, &kv) in k.iter().enumerate() {
            let sy = reflect101(y as isize + j as isize - r, h);
            let src = &tmp[sy * w..(sy + 1) * w];
            for (o, &v) in row.iter_mut().zip(src) {
                *o += kv * v;
            }
        }
    });
    Plane { w, h, d: out }
}

/// Normalized box filter of radius r ((2r+1)^2 window), BORDER_REFLECT (OpenCV boxFilter).
pub fn box_filter(p: &Plane, r: usize) -> Plane {
    let (w, h) = (p.w, p.h);
    let n = (2 * r + 1) as f32;
    let ri = r as isize;
    // horizontal running sum
    let mut tmp = vec![0.0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let src = &p.d[y * w..(y + 1) * w];
        let mut s: f64 = (-ri..=ri).map(|i| src[reflect(i, w)] as f64).sum();
        for x in 0..w {
            row[x] = (s / n as f64) as f32;
            s += src[reflect(x as isize + ri + 1, w)] as f64 - src[reflect(x as isize - ri, w)] as f64;
        }
    });
    // vertical running sum, processed in column blocks for cache friendliness
    let mut out = vec![0.0f32; w * h];
    const B: usize = 64;
    let blocks: Vec<usize> = (0..w).step_by(B).collect();
    let cols: Vec<Vec<f32>> = blocks
        .par_iter()
        .map(|&x0| {
            let bw = B.min(w - x0);
            let mut col = vec![0.0f32; bw * h];
            let mut s = vec![0.0f64; bw];
            for i in -ri..=ri {
                let sy = reflect(i, h);
                for k in 0..bw {
                    s[k] += tmp[sy * w + x0 + k] as f64;
                }
            }
            for y in 0..h {
                for k in 0..bw {
                    col[y * bw + k] = (s[k] / n as f64) as f32;
                }
                let add = reflect(y as isize + ri + 1, h);
                let sub = reflect(y as isize - ri, h);
                for k in 0..bw {
                    s[k] += tmp[add * w + x0 + k] as f64 - tmp[sub * w + x0 + k] as f64;
                }
            }
            col
        })
        .collect();
    for (bi, &x0) in blocks.iter().enumerate() {
        let bw = B.min(w - x0);
        for y in 0..h {
            out[y * w + x0..y * w + x0 + bw].copy_from_slice(&cols[bi][y * bw..(y + 1) * bw]);
        }
    }
    Plane { w, h, d: out }
}

/// Guided filter (He et al.) with guide I and input p.
pub fn guided_filter(i: &Plane, p: &Plane, r: usize, eps: f32) -> Plane {
    let mi = box_filter(i, r);
    let mp = box_filter(p, r);
    let cov = box_filter(&i.zip(p, |a, b| a * b), r).zip(&mi.zip(&mp, |a, b| a * b), |a, b| a - b);
    let var = box_filter(&i.map(|a| a * a), r).zip(&mi, |a, m| a - m * m);
    let a = cov.zip(&var, |c, v| c / (v + eps));
    let b = mp.zip(&a.zip(&mi, |a, m| a * m), |m, am| m - am);
    let ma = box_filter(&a, r);
    let mb = box_filter(&b, r);
    Plane { w: i.w, h: i.h, d: (0..i.d.len()).into_par_iter().map(|k| ma.d[k] * i.d[k] + mb.d[k]).collect() }
}

// --------------------------------------------------------------------------- pyramids (OpenCV pyrDown/pyrUp)

const K5: [f32; 5] = [1.0 / 16.0, 4.0 / 16.0, 6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];

pub fn pyr_down(p: &Plane) -> Plane {
    let blurred = sep_filter(p, &K5);
    let (w2, h2) = (p.w.div_ceil(2), p.h.div_ceil(2));
    let mut d = vec![0.0f32; w2 * h2];
    d.par_chunks_mut(w2).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            *o = blurred.d[(2 * y) * p.w + 2 * x];
        }
    });
    Plane { w: w2, h: h2, d }
}

/// Upsample to (w, h) (= 2x or 2x-1 of p): zero insertion + 5-tap kernel x2 per axis.
pub fn pyr_up(p: &Plane, w: usize, h: usize) -> Plane {
    // horizontal: out[x] = sum_k K5[k]*2 * up[x + k - 2], up[2i] = p[i], up[odd] = 0
    let mut tmp = vec![0.0f32; w * p.h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let src = &p.d[y * p.w..(y + 1) * p.w];
        for (x, o) in row.iter_mut().enumerate() {
            let mut s = 0.0;
            for (k, &kv) in K5.iter().enumerate() {
                let ux = reflect101(x as isize + k as isize - 2, 2 * p.w);
                if ux.is_multiple_of(2) {
                    s += 2.0 * kv * src[(ux / 2).min(p.w - 1)];
                }
            }
            *o = s;
        }
    });
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (k, &kv) in K5.iter().enumerate() {
            let uy = reflect101(y as isize + k as isize - 2, 2 * p.h);
            if uy.is_multiple_of(2) {
                let src = &tmp[(uy / 2).min(p.h - 1) * w..((uy / 2).min(p.h - 1) + 1) * w];
                for (o, &v) in row.iter_mut().zip(src) {
                    *o += 2.0 * kv * v;
                }
            }
        }
    });
    Plane { w, h, d: out }
}

/// 3x3 Laplacian (OpenCV ksize=1), BORDER_REFLECT_101.
pub fn laplacian(p: &Plane) -> Plane {
    let (w, h) = (p.w, p.h);
    let mut d = vec![0.0f32; w * h];
    d.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let ym = reflect101(y as isize - 1, h);
        let yp = reflect101(y as isize + 1, h);
        for (x, o) in row.iter_mut().enumerate() {
            let xm = reflect101(x as isize - 1, w);
            let xp = reflect101(x as isize + 1, w);
            *o = p.d[ym * w + x] + p.d[yp * w + x] + p.d[y * w + xm] + p.d[y * w + xp] - 4.0 * p.d[y * w + x];
        }
    });
    Plane { w, h, d }
}

// --------------------------------------------------------------------------- resampling

/// Area-averaging downscale (OpenCV INTER_AREA for shrinking).
pub fn resize_area(p: &Plane, w: usize, h: usize) -> Plane {
    if (w, h) == (p.w, p.h) {
        return p.clone();
    }
    let wx = area_weights(p.w, w);
    let wy = area_weights(p.h, h);
    let mut tmp = vec![0.0f32; w * p.h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let src = &p.d[y * p.w..(y + 1) * p.w];
        for (x, o) in row.iter_mut().enumerate() {
            *o = wx[x].iter().map(|&(i, k)| src[i] * k).sum();
        }
    });
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for &(sy, k) in &wy[y] {
            let src = &tmp[sy * w..(sy + 1) * w];
            for (o, &v) in row.iter_mut().zip(src) {
                *o += k * v;
            }
        }
    });
    Plane { w, h, d: out }
}

fn area_weights(n_in: usize, n_out: usize) -> Vec<Vec<(usize, f32)>> {
    let scale = n_in as f64 / n_out as f64;
    (0..n_out)
        .map(|o| {
            let (a, b) = (o as f64 * scale, (o + 1) as f64 * scale);
            let mut v = Vec::new();
            let mut i = a.floor() as usize;
            while (i as f64) < b && i < n_in {
                let lo = a.max(i as f64);
                let hi = b.min((i + 1) as f64);
                if hi > lo {
                    v.push((i, ((hi - lo) / scale) as f32));
                }
                i += 1;
            }
            v
        })
        .collect()
}

/// Bilinear resize with half-pixel centers (OpenCV INTER_LINEAR).
pub fn resize_bilinear(p: &Plane, w: usize, h: usize) -> Plane {
    if (w, h) == (p.w, p.h) {
        return p.clone();
    }
    let tx = lin_taps(p.w, w);
    let ty = lin_taps(p.h, h);
    let mut d = vec![0.0f32; w * h];
    d.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let (y0, y1, fy) = ty[y];
        let r0 = &p.d[y0 * p.w..(y0 + 1) * p.w];
        let r1 = &p.d[y1 * p.w..(y1 + 1) * p.w];
        for (x, o) in row.iter_mut().enumerate() {
            let (x0, x1, fx) = tx[x];
            let a = r0[x0] + (r0[x1] - r0[x0]) * fx;
            let b = r1[x0] + (r1[x1] - r1[x0]) * fx;
            *o = a + (b - a) * fy;
        }
    });
    Plane { w, h, d }
}

pub fn lin_taps(n_in: usize, n_out: usize) -> Vec<(usize, usize, f32)> {
    let scale = n_in as f32 / n_out as f32;
    (0..n_out)
        .map(|o| {
            let s = ((o as f32 + 0.5) * scale - 0.5).max(0.0);
            let i0 = (s.floor() as usize).min(n_in - 1);
            let i1 = (i0 + 1).min(n_in - 1);
            (i0, i1, s - i0 as f32)
        })
        .collect()
}

// --------------------------------------------------------------------------- stats

/// Percentile (0..100) by selection; NaNs are ignored.
pub fn percentile(v: &[f32], pct: f32) -> f32 {
    let mut a: Vec<f32> = v.iter().copied().filter(|x| !x.is_nan()).collect();
    if a.is_empty() {
        return 0.0;
    }
    let pos = (pct / 100.0).clamp(0.0, 1.0) * (a.len() - 1) as f32;
    let lo = pos.floor() as usize;
    let frac = pos - lo as f32;
    let (_, &mut x0, rest) = a.select_nth_unstable_by(lo, |p, q| p.total_cmp(q));
    let x1 = if frac > 0.0 && !rest.is_empty() { rest.iter().copied().fold(f32::INFINITY, f32::min) } else { x0 };
    x0 + (x1 - x0) * frac
}

pub fn median(v: &[f32]) -> f32 {
    percentile(v, 50.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_filter_constant() {
        let p = Plane::filled(37, 23, 2.5);
        let b = box_filter(&p, 5);
        assert!(b.d.iter().all(|&v| (v - 2.5).abs() < 1e-5));
    }

    #[test]
    fn pyr_roundtrip_constant() {
        let p = Plane::filled(33, 17, 1.0);
        let d = pyr_down(&p);
        assert_eq!((d.w, d.h), (17, 9));
        let u = pyr_up(&d, 33, 17);
        assert!(u.d.iter().all(|&v| (v - 1.0).abs() < 1e-5), "{:?}", &u.d[..5]);
    }

    #[test]
    fn resize_area_mean() {
        let mut p = Plane::new(4, 2);
        p.d = vec![1.0, 3.0, 5.0, 7.0, 1.0, 3.0, 5.0, 7.0];
        let r = resize_area(&p, 2, 1);
        assert_eq!(r.d, vec![2.0, 6.0]);
    }

    #[test]
    fn percentile_basic() {
        let v: Vec<f32> = (0..101).map(|x| x as f32).collect();
        assert_eq!(percentile(&v, 50.0), 50.0);
        assert!((percentile(&v, 99.5) - 99.5).abs() < 1e-4);
    }
}
