//! How much an SDR candidate looks like the HDR (ADR 0009): local contrast compared in a
//! perceptual brightness scale.
//!
//! Both images are turned into perceived brightness with the PQ curve (SDR white = 203 nits,
//! BT.2408; the HDR keeps its highlights above it), split into 5 band-pass levels (Laplacian
//! pyramid) and compared level by level. The score is the negative mean absolute difference:
//! higher = more alike, 0 = identical.
//!
//! Chosen over TMQI by checking which candidate users actually picked: on 13 sample images, the
//! picked effect ranked 3.0th on average of 11 with this score (TMQI: 5.0th, random: 6th).

use crate::color::luminance;
use crate::image::{pyr_down, pyr_up, Plane, Rgb};
use crate::tmo::pq_encode;
use rayon::prelude::*;

const SDR_WHITE_NITS: f32 = 203.0;
const LEVELS: usize = 5;

fn perceived(img: &Rgb) -> Plane {
    Plane {
        w: img.w,
        h: img.h,
        d: (0..img.len())
            .into_par_iter()
            .map(|i| pq_encode(luminance([img.c[0][i], img.c[1][i], img.c[2][i]]).max(0.0) * SDR_WHITE_NITS))
            .collect(),
    }
}

fn bands(p: Plane) -> Vec<Plane> {
    let mut out = Vec::with_capacity(LEVELS);
    let mut cur = p;
    for _ in 0..LEVELS {
        if cur.w < 2 || cur.h < 2 {
            break;
        }
        let down = pyr_down(&cur);
        let up = pyr_up(&down, cur.w, cur.h);
        out.push(cur.zip(&up, |a, b| a - b));
        cur = down;
    }
    out
}

/// The HDR side, prepared once and compared with several candidates.
pub struct Reference {
    bands: Vec<Plane>,
}

impl Reference {
    /// `hdr`: linear, 1.0 = SDR white.
    pub fn new(hdr: &Rgb) -> Self {
        Self { bands: bands(perceived(hdr)) }
    }

    /// `sdr`: linear SDR in [0, 1], same size as the HDR.
    pub fn score(&self, sdr: &Rgb) -> f64 {
        let b = bands(perceived(sdr));
        let per_level: Vec<f64> = self
            .bands
            .iter()
            .zip(&b)
            .map(|(x, y)| x.d.par_iter().zip(&y.d).map(|(a, b)| (a - b).abs() as f64).sum::<f64>() / x.d.len() as f64)
            .collect();
        -per_level.iter().sum::<f64>() / per_level.len().max(1) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_is_best_and_flattening_is_worse() {
        let (w, h) = (64, 48);
        let mut hdr = Rgb::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let v = if (x / 8 + y / 8) % 2 == 0 { 2.0 } else { 0.1 };
                for c in 0..3 {
                    hdr.c[c][y * w + x] = v;
                }
            }
        }
        let r = Reference::new(&hdr);
        let clipped = hdr.map_px(|p| p.map(|v| v.min(1.0)));
        let flat = hdr.map_px(|p| p.map(|v| 0.3 + 0.1 * v.min(1.0)));
        let s_clip = r.score(&clipped);
        let s_flat = r.score(&flat);
        assert!(r.score(&hdr) > -1e-9);
        assert!(s_clip > s_flat, "keeping contrast beats flattening: {s_clip} vs {s_flat}");
    }
}
