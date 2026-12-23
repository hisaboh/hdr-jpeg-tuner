//! h2s-core: Ultra HDR (JPEG + gain map) -> Ultra HDR with a tone-mapped SDR base.
//!
//! See docs/adr for the design decisions. Entry points: [`Source`] and [`Settings`].

pub mod color;
pub mod image;
pub mod jpeg;
pub mod meta;
pub mod similarity;
pub mod tmo;
pub mod tmqi;
pub mod uhdr;

pub use meta::GainMapMeta;
pub use tmo::Method;

use crate::image::{resize_area, Rgb};
use rayon::prelude::*;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not an Ultra HDR JPEG: {0}")]
    NotUltraHdr(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("malformed JPEG: {0}")]
    Format(String),
    #[error("decode failed: {0}")]
    Decode(String),
    #[error("encode failed: {0}")]
    Encode(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Per-image choice (ADR 0005, 0006, 0008).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// HDR strength k: gain (in stops) x k. 1.0 = original.
    pub hdr_strength: f32,
    /// SDR: None = camera SDR, Some((method, strength)) = tone mapped, blended with the camera SDR.
    pub sdr: Option<(Method, f32)>,
}

impl Default for Settings {
    /// HDR 100 %, camera SDR (ADR 0008).
    fn default() -> Self {
        Self { hdr_strength: 1.0, sdr: None }
    }
}

/// What an export has to do for given settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportKind {
    /// Nothing changed: copy the original bytes.
    Copy,
    /// Only the HDR strength changed: rewrite metadata, pixels untouched.
    Metadata,
    /// The SDR base changed: re-encode base and build a new gain map.
    Reencode,
}

impl Settings {
    pub fn export_kind(&self) -> ExportKind {
        match self.sdr {
            Some((_, t)) if t != 0.0 => ExportKind::Reencode,
            _ if (self.hdr_strength - 1.0).abs() > 1e-6 => ExportKind::Metadata,
            _ => ExportKind::Copy,
        }
    }
}

/// A loaded Ultra HDR file.
pub struct Source {
    pub container: uhdr::Container,
}

impl Source {
    pub fn from_bytes(data: Vec<u8>) -> Result<Self> {
        Ok(Self { container: uhdr::Container::parse(data)? })
    }

    pub fn meta(&self) -> &GainMapMeta {
        &self.container.meta
    }

    /// Decode base + gain map, optionally downscaled so the long side is <= max_side.
    pub fn decode(&self, max_side: Option<usize>) -> Result<Decoded> {
        let (base, gm) = rayon::join(|| self.container.decode_base(), || self.container.decode_gainmap());
        let mut base = base?;
        if let Some(m) = max_side {
            let s = m as f32 / base.w.max(base.h) as f32;
            if s < 1.0 {
                let (w, h) = (((base.w as f32 * s).round() as usize).max(1), ((base.h as f32 * s).round() as usize).max(1));
                base = base.map_planes(|p| resize_area(p, w, h));
            }
        }
        Ok(Decoded { base, gainmap: gm?, meta: self.container.meta.clone() })
    }

    /// Produce the output file for the given settings (full resolution).
    pub fn export(&self, s: &Settings, gainmap: uhdr::GainmapFormat) -> Result<Vec<u8>> {
        match s.export_kind() {
            ExportKind::Copy => Ok(self.container.data.clone()),
            ExportKind::Metadata => self.container.with_scaled_gain(s.hdr_strength),
            ExportKind::Reencode => {
                let d = self.decode(None)?;
                let cap_max = d.meta.cap_max * s.hdr_strength;
                let (sdr, hdr) = d.render(s);
                drop(d);
                let (w, h) = (sdr.w, sdr.h);
                let px = to_srgb_u8(&sdr);
                drop(sdr);
                uhdr::encode(
                    &px,
                    w,
                    h,
                    &hdr,
                    &uhdr::EncodeParams {
                        original_primary: self.container.primary_bytes(),
                        original_gainmap: Some(self.container.gainmap_bytes()),
                        gainmap,
                        cap_max,
                    },
                )
            }
        }
    }
}

/// Decoded pixels of a source (possibly downscaled).
pub struct Decoded {
    /// Linear camera SDR.
    pub base: Rgb,
    pub gainmap: Vec<image::Plane>,
    pub meta: GainMapMeta,
}

impl Decoded {
    /// HDR at strength k (linear, 1.0 = SDR white) and its peak.
    pub fn hdr(&self, k: f32) -> (Rgb, f32) {
        (uhdr::reconstruct_hdr(&self.base, &self.gainmap, &self.meta, k), (self.meta.cap_max * k).exp2())
    }

    /// Tone-mapped SDR at 100 % for a method (from the HDR at strength 1, ADR 0006).
    pub fn tone_mapped(&self, method: Method) -> Rgb {
        let (hdr, peak) = self.hdr(1.0);
        self.tone_map(method, &hdr, peak)
    }

    /// Effect strength (%) chosen from the photo, see [`tmo::auto_strength`].
    pub fn auto_strength(&self, method: Method) -> u32 {
        tmo::auto_strength(&self.base, &self.tone_mapped(method))
    }

    fn tone_map(&self, method: Method, hdr: &Rgb, peak: f32) -> Rgb {
        let mask = (method == Method::GainMask).then(|| self.gain_mask(hdr));
        tmo::tone_map_with(method, hdr, peak, mask.as_ref(), Some(&self.base))
    }

    /// Where the gain map lifts the image: mean log2 gain over channels / max gain, in 0..1.
    fn gain_mask(&self, hdr: &Rgb) -> image::Plane {
        use rayon::prelude::*;
        let m = &self.meta;
        let top = m.gain_max.iter().cloned().fold(1e-3f32, f32::max);
        image::Plane {
            w: hdr.w,
            h: hdr.h,
            d: (0..hdr.len())
                .into_par_iter()
                .map(|i| {
                    let g: f32 = (0..3)
                        .map(|c| ((hdr.c[c][i] + m.offset_hdr[c]).max(1e-6) / (self.base.c[c][i] + m.offset_sdr[c]).max(1e-6)).log2())
                        .sum::<f32>()
                        / 3.0;
                    (g / top).clamp(0.0, 1.0)
                })
                .collect(),
        }
    }

    /// (SDR, HDR target) for settings. SDR is linear [0, 1].
    pub fn render(&self, s: &Settings) -> (Rgb, Rgb) {
        let sdr = match s.sdr {
            Some((m, t)) if t != 0.0 => {
                // only one full-size HDR alive at a time (memory at full resolution)
                let (hdr1, peak) = self.hdr(1.0);
                let tm = self.tone_map(m, &hdr1, peak);
                let sdr = tmo::blend_strength(&self.base, &tm, t);
                drop(tm);
                if (s.hdr_strength - 1.0).abs() < 1e-6 {
                    return (sdr, hdr1);
                }
                sdr
            }
            _ => self.base.clone(),
        };
        (sdr, self.hdr(s.hdr_strength).0)
    }
}

/// Linear RGB -> interleaved 8-bit sRGB.
pub fn to_srgb_u8(img: &Rgb) -> Vec<u8> {
    let mut px = vec![0u8; img.len() * 3];
    px.par_chunks_mut(3).enumerate().for_each(|(i, o)| {
        for c in 0..3 {
            o[c] = color::encode_u8(img.c[c][i]);
        }
    });
    px
}
