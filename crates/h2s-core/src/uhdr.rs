//! Ultra HDR container: locate the gain map, reconstruct HDR, build new files.
//!
//! Layout written (same as the camera / Android): primary JPEG with Exif (kept), XMP
//! (hdrgm:Version + GContainer), ISO 21496-1 version block and MPF; then the gain map JPEG
//! with full XMP + ISO metadata; then any other MPF images of the original (e.g. a preview)
//! when they are still valid.

use crate::color::srgb_lut;
use crate::image::{lin_taps, resize_area, Plane, Rgb};
use crate::jpeg::{self, EncodeSettings, Segment, APP1, APP2};
use crate::meta::{self, GainMapMeta, ISO_URN, XMP_NS};
use crate::{Error, Result};
use rayon::prelude::*;
use std::ops::Range;

/// A parsed Ultra HDR file (borrowing nothing; keeps the original bytes).
pub struct Container {
    pub data: Vec<u8>,
    pub primary: Range<usize>,
    pub gainmap: Range<usize>,
    /// Other MPF images (e.g. a camera preview): (range, MP attribute).
    pub others: Vec<(Range<usize>, u32)>,
    pub meta: GainMapMeta,
    /// Where the metadata came from ("iso" or "xmp").
    pub meta_source: &'static str,
    pub icc: Option<Vec<u8>>,
}

impl Container {
    pub fn parse(data: Vec<u8>) -> Result<Self> {
        let (psegs, _) = jpeg::header_segments(&data)?;
        let primary_end = jpeg::image_end(&data)?;
        let icc = jpeg::icc_profile(&psegs);

        // candidate secondary images: MPF first, then anything after the primary
        let mut images: Vec<(Range<usize>, u32)> = mpf_images(&data, &psegs)?;
        if images.is_empty() {
            let mut i = primary_end;
            while let Some(p) = find_soi(&data, i) {
                match jpeg::image_end(&data[p..]) {
                    Ok(len) => {
                        images.push((p..p + len, 0));
                        i = p + len;
                    }
                    Err(_) => i = p + 2,
                }
            }
        }

        let mut found = None;
        for (idx, (r, _)) in images.iter().enumerate() {
            if let Some((m, src)) = read_gainmap_meta(&data[r.clone()])? {
                found = Some((idx, m, src));
                break;
            }
        }
        let (gidx, meta, meta_source) = found.ok_or_else(|| Error::NotUltraHdr("no gain map found".into()))?;
        if meta.base_is_hdr {
            return Err(Error::Unsupported("HDR base rendition (BaseRenditionIsHDR=True) is not supported".into()));
        }
        let gainmap = images[gidx].0.clone();
        let others = images.into_iter().enumerate().filter(|(i, _)| *i != gidx).map(|(_, x)| x).collect();
        Ok(Self { data, primary: 0..primary_end, gainmap, others, meta, meta_source, icc })
    }

    pub fn primary_bytes(&self) -> &[u8] {
        &self.data[self.primary.clone()]
    }
    pub fn gainmap_bytes(&self) -> &[u8] {
        &self.data[self.gainmap.clone()]
    }

    /// Decode the base image to linear RGB.
    pub fn decode_base(&self) -> Result<Rgb> {
        let d = jpeg::decode(self.primary_bytes())?;
        Ok(to_linear(&d))
    }

    /// Decode the gain map: planes with values 0..1 as stored (1 or 3 planes).
    pub fn decode_gainmap(&self) -> Result<Vec<Plane>> {
        let d = jpeg::decode(self.gainmap_bytes())?;
        let n = d.width * d.height;
        Ok((0..d.channels)
            .map(|c| Plane {
                w: d.width,
                h: d.height,
                d: (0..n).map(|i| d.pixels[i * d.channels + c] as f32 / 255.0).collect(),
            })
            .collect())
    }

    /// Copy of the file with the gain (in stops) and headroom scaled by k. Pixels untouched (ADR 0005).
    pub fn with_scaled_gain(&self, k: f32) -> Result<Vec<u8>> {
        let meta = self.meta.scaled(k);
        let gm = replace_gainmap_meta(self.gainmap_bytes(), &meta)?;
        let others: Vec<(&[u8], u32)> = self.others.iter().map(|(r, a)| (&self.data[r.clone()], *a)).collect();
        assemble(self.primary_bytes(), &gm, &others)
    }
}

/// Decoded JPEG (8-bit sRGB) -> linear RGB planes.
pub fn to_linear(d: &jpeg::Decoded) -> Rgb {
    let lut = srgb_lut();
    let n = d.width * d.height;
    let mut out = Rgb::new(d.width, d.height);
    for c in 0..3 {
        let cc = c.min(d.channels - 1);
        out.c[c].par_iter_mut().enumerate().for_each(|(i, v)| *v = lut[d.pixels[i * d.channels + cc] as usize]);
    }
    debug_assert_eq!(out.len(), n);
    out
}

/// Reconstruct linear HDR: (SDR + o_sdr) * 2^(G * weight) - o_hdr, with G from the gain map.
pub fn reconstruct_hdr(base: &Rgb, gainmap: &[Plane], meta: &GainMapMeta, weight: f32) -> Rgb {
    let (w, h) = (base.w, base.h);
    // bilinear upsampling of the gain map on the fly (no full-resolution copy)
    let gw = gainmap[0].w;
    let tx = lin_taps(gw, w);
    let ty = lin_taps(gainmap[0].h, h);
    let mut out = Rgb::new(w, h);
    for c in 0..3 {
        let g = &gainmap[c.min(gainmap.len() - 1)];
        let (lo, hi, gamma) = (meta.gain_min[c], meta.gain_max[c], meta.gamma[c]);
        let (os, oh) = (meta.offset_sdr[c], meta.offset_hdr[c]);
        let src = &base.c[c];
        out.c[c].par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let (y0, y1, fy) = ty[y];
            let r0 = &g.d[y0 * gw..(y0 + 1) * gw];
            let r1 = &g.d[y1 * gw..(y1 + 1) * gw];
            let srow = &src[y * w..(y + 1) * w];
            for (x, v) in row.iter_mut().enumerate() {
                let (x0, x1, fx) = tx[x];
                let a = r0[x0] + (r0[x1] - r0[x0]) * fx;
                let b = r1[x0] + (r1[x1] - r1[x0]) * fx;
                let mut g = (a + (b - a) * fy).clamp(0.0, 1.0);
                if gamma != 1.0 {
                    g = g.powf(1.0 / gamma);
                }
                let logb = lo + (hi - lo) * g;
                *v = ((srow[x] + os) * (logb * weight).exp2() - oh).max(0.0);
            }
        });
    }
    out
}

/// Build a gain map reproducing `hdr` from `base` (both linear, same size). ADR 0001 / 0007.
/// Returns 8-bit RGB pixels (interleaved), its size, and the metadata.
pub fn compute_gainmap(base: &Rgb, hdr: &Rgb, scale: usize, cap_max: f32) -> (Vec<u8>, usize, usize, GainMapMeta) {
    const O: f32 = 1.0 / 64.0;
    let (gw, gh) = ((base.w / scale).max(1), (base.h / scale).max(1));
    let logs: Vec<Plane> = (0..3)
        .into_par_iter()
        .map(|c| {
            let p = Plane {
                w: base.w,
                h: base.h,
                d: base.c[c].iter().zip(&hdr.c[c]).map(|(&b, &h)| ((h.max(0.0) + O) / (b.max(0.0) + O)).log2()).collect(),
            };
            if (gw, gh) == (base.w, base.h) { p } else { resize_area(&p, gw, gh) }
        })
        .collect();
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    for p in &logs {
        for &v in &p.d {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    if hi - lo < 1e-4 {
        hi = lo + 1e-4;
    }
    let n = gw * gh;
    let mut px = vec![0u8; n * 3];
    px.par_chunks_mut(3).enumerate().for_each(|(i, o)| {
        for c in 0..3 {
            o[c] = (((logs[c].d[i] - lo) / (hi - lo)).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    });
    let meta = GainMapMeta { gain_min: [lo; 3], gain_max: [hi; 3], cap_max: cap_max.max(1e-3), ..GainMapMeta::default() };
    (px, gw, gh, meta)
}

/// Coarsest gain map resolution used with [`GainmapFormat::MatchOriginal`] (1/2).
pub const MAX_GAINMAP_SCALE: usize = 2;

/// How the new gain map is stored (ADR 0007, 0015).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GainmapFormat {
    /// Same resolution as the base, no chroma subsampling: reproduces the HDR most exactly.
    Full,
    /// Same resolution ratio (at most 1/2) and chroma subsampling as the original gain map.
    /// The default: about the same file size as the original.
    #[default]
    MatchOriginal,
    /// 1/n resolution, no chroma subsampling.
    Scaled(usize),
}

/// Encode a complete Ultra HDR file from an 8-bit sRGB base and a target HDR.
pub struct EncodeParams<'a> {
    /// Original primary JPEG: its Exif/ICC and compression settings are reused (ADR 0015).
    pub original_primary: &'a [u8],
    /// Original gain map JPEG: its compression settings are reused.
    pub original_gainmap: Option<&'a [u8]>,
    pub gainmap: GainmapFormat,
    pub cap_max: f32,
}

pub fn encode(base_srgb: &[u8], w: usize, h: usize, hdr: &Rgb, p: &EncodeParams) -> Result<Vec<u8>> {
    // 1. base JPEG with the original's tables; gain map computed against the decoded base
    let base_settings = EncodeSettings::from_jpeg(p.original_primary).unwrap_or_default();
    let base_jpg = jpeg::encode(base_srgb, w, h, 3, &base_settings)?;
    let base_lin = to_linear(&jpeg::decode(&base_jpg)?);
    let mut gm_settings = p.original_gainmap.and_then(|g| EncodeSettings::from_jpeg(g).ok()).unwrap_or_default();
    gm_settings.grayscale = false;
    let scale = match p.gainmap {
        GainmapFormat::Full => 1,
        GainmapFormat::Scaled(n) => n.max(1),
        GainmapFormat::MatchOriginal => match (jpeg::dimensions(p.original_primary), p.original_gainmap.and_then(jpeg::dimensions)) {
            // never coarser than 1/2: finer detail of the new base needs it (ADR 0007)
            (Some((bw, _)), Some((gw, _))) if gw > 0 => ((bw as f32 / gw as f32).round() as usize).clamp(1, MAX_GAINMAP_SCALE),
            _ => 1,
        },
    };
    if p.gainmap != GainmapFormat::MatchOriginal {
        gm_settings.sampling = (1, 1); // no chroma subsampling
    }
    let (gm_px, gw, gh, meta) = compute_gainmap(&base_lin, hdr, scale, p.cap_max);
    let gm_jpg = jpeg::encode(&gm_px, gw, gh, 3, &gm_settings)?;
    let gm = replace_gainmap_meta(&gm_jpg, &meta)?;

    // 2. primary: original APP segments (Exif, ICC, ...) + the new compressed image data
    let (orig_segs, _) = jpeg::header_segments(p.original_primary)?;
    let (_, rest) = jpeg::split_after_app(&base_jpg)?;
    let mut primary = vec![0xFF, jpeg::SOI];
    for s in orig_segs.iter().filter(|s| (0xE0..=0xEF).contains(&s.marker)) {
        primary.extend(jpeg::segment(s.marker, &s.data)?);
    }
    primary.extend_from_slice(rest);
    assemble(&primary, &gm, &[])
}

// --------------------------------------------------------------------------- helpers

fn find_soi(d: &[u8], from: usize) -> Option<usize> {
    (from..d.len().saturating_sub(2)).find(|&i| d[i] == 0xFF && d[i + 1] == 0xD8 && d[i + 2] == 0xFF)
}

/// MPF image list (excluding the primary): (absolute range, attribute).
fn mpf_images(d: &[u8], segs: &[Segment]) -> Result<Vec<(Range<usize>, u32)>> {
    let Some(s) = segs.iter().find(|s| s.marker == APP2 && s.data.starts_with(b"MPF\0")) else {
        return Ok(vec![]);
    };
    let base = s.offset + 4 + 4; // marker+len, "MPF\0"
    let t = &s.data[4..];
    let le = t.starts_with(b"II");
    let u16_ = |o: usize| -> Option<u16> {
        let b: [u8; 2] = t.get(o..o + 2)?.try_into().ok()?;
        Some(if le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    };
    let u32_ = |o: usize| -> Option<u32> {
        let b: [u8; 4] = t.get(o..o + 4)?.try_into().ok()?;
        Some(if le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    };
    let bad = || Error::Format("bad MPF".into());
    let ifd = u32_(4).ok_or_else(bad)? as usize;
    let n = u16_(ifd).ok_or_else(bad)? as usize;
    let mut entries = None;
    for k in 0..n {
        let e = ifd + 2 + 12 * k;
        if u16_(e) == Some(0xB002) {
            entries = Some((u32_(e + 8).ok_or_else(bad)? as usize, u32_(e + 4).ok_or_else(bad)? as usize));
        }
    }
    let Some((off, count)) = entries else { return Ok(vec![]) };
    let mut out = vec![];
    for k in 1..count / 16 {
        let q = off + 16 * k;
        let attr = u32_(q).ok_or_else(bad)?;
        let size = u32_(q + 4).ok_or_else(bad)? as usize;
        let o = u32_(q + 8).ok_or_else(bad)? as usize;
        let start = base + o;
        if start + size <= d.len() && size > 0 {
            out.push((start..start + size, attr));
        }
    }
    Ok(out)
}

/// Gain map metadata of a secondary JPEG: ISO 21496-1 preferred, XMP as fallback.
fn read_gainmap_meta(jpg: &[u8]) -> Result<Option<(GainMapMeta, &'static str)>> {
    let Ok((segs, _)) = jpeg::header_segments(jpg) else { return Ok(None) };
    let mut xmp = None;
    for s in &segs {
        if s.marker == APP2 && s.data.starts_with(ISO_URN) {
            if let Some(m) = GainMapMeta::from_iso(&s.data[ISO_URN.len()..])? {
                return Ok(Some((m, "iso")));
            }
        }
        if s.marker == APP1 && s.data.starts_with(XMP_NS) {
            xmp = GainMapMeta::from_xmp(&String::from_utf8_lossy(&s.data[XMP_NS.len()..]));
        }
    }
    Ok(xmp.map(|m| (m, "xmp")))
}

/// Replace (or add) the XMP / ISO metadata of a gain map JPEG, keeping the image data.
fn replace_gainmap_meta(gm: &[u8], meta: &GainMapMeta) -> Result<Vec<u8>> {
    let (segs, _) = jpeg::header_segments(gm)?;
    let (_, rest) = jpeg::split_after_app(gm)?;
    let mut out = vec![0xFF, jpeg::SOI];
    out.extend(jpeg::segment(APP1, &meta.to_xmp())?);
    out.extend(jpeg::segment(APP2, &meta.to_iso())?);
    for s in segs.iter().filter(|s| (0xE0..=0xEF).contains(&s.marker)) {
        let ours = (s.marker == APP1 && s.data.starts_with(XMP_NS)) || (s.marker == APP2 && s.data.starts_with(ISO_URN));
        if !ours && s.marker != 0xE0 {
            out.extend(jpeg::segment(s.marker, &s.data)?);
        }
    }
    out.extend_from_slice(rest);
    Ok(out)
}

/// APP segments that tie the primary image to its gain map (MPF, ISO 21496-1, gain map XMP).
fn is_gainmap_segment(s: &Segment) -> bool {
    let is_mpf = s.marker == APP2 && s.data.starts_with(b"MPF\0");
    let is_iso = s.marker == APP2 && s.data.starts_with(ISO_URN);
    let is_gm_xmp = s.marker == APP1 && s.data.starts_with(XMP_NS) && {
        let x = String::from_utf8_lossy(&s.data);
        x.contains("hdr-gain-map") || x.contains("photos/1.0/container")
    };
    is_mpf || is_iso || is_gm_xmp
}

/// The primary image alone, as a plain SDR JPEG: gain-map related segments are removed;
/// Exif, ICC and the compressed data are kept unchanged.
pub fn sdr_only(file: &[u8]) -> Result<Vec<u8>> {
    let c = Container::parse(file.to_vec())?;
    let primary = c.primary_bytes();
    let (segs, _) = jpeg::header_segments(primary)?;
    let (_, rest) = jpeg::split_after_app(primary)?;
    let mut out = vec![0xFF, jpeg::SOI];
    for s in segs.iter().filter(|s| (0xE0..=0xEF).contains(&s.marker) && !is_gainmap_segment(s)) {
        out.extend(jpeg::segment(s.marker, &s.data)?);
    }
    out.extend_from_slice(rest);
    Ok(out)
}

/// Build the final file: primary (its gain-map related APP segments replaced) + gain map + others.
pub fn assemble(primary: &[u8], gainmap: &[u8], others: &[(&[u8], u32)]) -> Result<Vec<u8>> {
    let (segs, _) = jpeg::header_segments(primary)?;
    let (_, rest) = jpeg::split_after_app(primary)?;
    let keep = |s: &&Segment| (0xE0..=0xEF).contains(&s.marker) && !is_gainmap_segment(s);
    let mut pre = vec![0xFF, jpeg::SOI];
    for s in segs.iter().filter(keep) {
        pre.extend(jpeg::segment(s.marker, &s.data)?);
    }
    pre.extend(jpeg::segment(APP1, &meta::primary_xmp(gainmap.len()))?);
    pre.extend(jpeg::segment(APP2, &meta::iso_version_only())?);

    let n_images = 2 + others.len();
    let mpf_len = jpeg::segment(APP2, &mpf_payload(&vec![(0, 0, 0); n_images]))?.len();
    let primary_len = pre.len() + mpf_len + rest.len();
    let mpf_hdr = pre.len() + 4 + 4; // position of the TIFF header inside the file
    let mut entries = vec![(0x030000u32, primary_len as u32, 0u32)];
    let mut pos = primary_len;
    entries.push((0, gainmap.len() as u32, (pos - mpf_hdr) as u32));
    pos += gainmap.len();
    for (img, attr) in others {
        entries.push((*attr, img.len() as u32, (pos - mpf_hdr) as u32));
        pos += img.len();
    }
    let mpf = jpeg::segment(APP2, &mpf_payload(&entries))?;
    debug_assert_eq!(mpf.len(), mpf_len);

    let mut out = Vec::with_capacity(pos);
    out.extend(pre);
    out.extend(mpf);
    out.extend_from_slice(rest);
    out.extend_from_slice(gainmap);
    for (img, _) in others {
        out.extend_from_slice(img);
    }
    Ok(out)
}

/// MPF APP2 payload (little endian) for (attribute, size, offset) entries.
fn mpf_payload(entries: &[(u32, u32, u32)]) -> Vec<u8> {
    let n_tags = 3u16;
    let ifd_off = 8u32;
    let entries_off = ifd_off + 2 + 12 * n_tags as u32 + 4;
    let mut t = Vec::new();
    t.extend_from_slice(b"MPF\0II*\0");
    t.extend_from_slice(&ifd_off.to_le_bytes());
    t.extend_from_slice(&n_tags.to_le_bytes());
    t.extend_from_slice(&0xB000u16.to_le_bytes());
    t.extend_from_slice(&7u16.to_le_bytes());
    t.extend_from_slice(&4u32.to_le_bytes());
    t.extend_from_slice(b"0100");
    t.extend_from_slice(&0xB001u16.to_le_bytes());
    t.extend_from_slice(&4u16.to_le_bytes());
    t.extend_from_slice(&1u32.to_le_bytes());
    t.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    t.extend_from_slice(&0xB002u16.to_le_bytes());
    t.extend_from_slice(&7u16.to_le_bytes());
    t.extend_from_slice(&(16 * entries.len() as u32).to_le_bytes());
    t.extend_from_slice(&entries_off.to_le_bytes());
    t.extend_from_slice(&0u32.to_le_bytes());
    for &(attr, size, off) in entries {
        t.extend_from_slice(&attr.to_le_bytes());
        t.extend_from_slice(&size.to_le_bytes());
        t.extend_from_slice(&off.to_le_bytes());
        t.extend_from_slice(&0u16.to_le_bytes());
        t.extend_from_slice(&0u16.to_le_bytes());
    }
    t
}
