//! Low-level JPEG helpers: marker segments, decode to RGB, and encode with given
//! quantization tables / chroma subsampling (ADR 0015).

use crate::{Error, Result};
use jpeg_encoder::{ColorType, Encoder, QuantizationTableType, SamplingFactor};
use zune_core::colorspace::ColorSpace;
use zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

pub const SOI: u8 = 0xD8;
pub const EOI: u8 = 0xD9;
pub const SOS: u8 = 0xDA;
pub const DQT: u8 = 0xDB;
pub const APP1: u8 = 0xE1;
pub const APP2: u8 = 0xE2;

/// JPEG zigzag order: ZIGZAG[k] = natural index of the k-th coefficient in a DQT segment.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27,
    20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58,
    59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// A marker segment before SOS: `data` is the payload (after the 2-byte length).
#[derive(Clone, Debug)]
pub struct Segment {
    pub marker: u8,
    /// Byte offset of the 0xFF of the marker, relative to the slice it was parsed from.
    pub offset: usize,
    pub data: Vec<u8>,
}

/// Parse the header segments of the JPEG starting at `buf[0]` (must be SOI), up to (not
/// including) SOS. Returns the segments and the offset of the SOS marker.
pub fn header_segments(buf: &[u8]) -> Result<(Vec<Segment>, usize)> {
    if buf.len() < 4 || buf[0] != 0xFF || buf[1] != SOI {
        return Err(Error::Format("not a JPEG (missing SOI)".into()));
    }
    let mut i = 2;
    let mut segs = Vec::new();
    loop {
        // skip fill bytes
        while i + 1 < buf.len() && buf[i] == 0xFF && buf[i + 1] == 0xFF {
            i += 1;
        }
        if i + 4 > buf.len() || buf[i] != 0xFF {
            return Err(Error::Format(format!("bad marker at {i}")));
        }
        let m = buf[i + 1];
        if m == SOS {
            return Ok((segs, i));
        }
        if m == EOI || (0xD0..=0xD7).contains(&m) || m == 0x01 {
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([buf[i + 2], buf[i + 3]]) as usize;
        if len < 2 || i + 2 + len > buf.len() {
            return Err(Error::Format(format!("truncated segment {m:#x} at {i}")));
        }
        segs.push(Segment { marker: m, offset: i, data: buf[i + 4..i + 2 + len].to_vec() });
        i += 2 + len;
    }
}

/// Find the end (exclusive, just after EOI) of the JPEG that starts at `buf[0]`.
pub fn image_end(buf: &[u8]) -> Result<usize> {
    let (_, sos) = header_segments(buf)?;
    let mut i = sos + 2;
    while i + 1 < buf.len() {
        if buf[i] == 0xFF {
            let m = buf[i + 1];
            if m == EOI {
                return Ok(i + 2);
            }
            // 0x00 stuffing, RSTn and further SOS/DHT (progressive) are part of the scan data
            if m != 0x00 && m != 0xFF && !(0xD0..=0xD7).contains(&m) && m != SOS {
                // a marker segment between scans (DHT, DQT, ...): skip its payload
                if i + 3 < buf.len() && (0xC0..=0xFE).contains(&m) {
                    let len = u16::from_be_bytes([buf[i + 2], buf[i + 3]]) as usize;
                    i += 2 + len;
                    continue;
                }
            }
        }
        i += 1;
    }
    Err(Error::Format("missing EOI".into()))
}

/// Encode one marker segment.
pub fn segment(marker: u8, payload: &[u8]) -> Result<Vec<u8>> {
    if payload.len() + 2 > 0xFFFF {
        return Err(Error::Format(format!("segment {marker:#x} too large ({} bytes)", payload.len())));
    }
    let mut v = Vec::with_capacity(payload.len() + 4);
    v.extend_from_slice(&[0xFF, marker]);
    v.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    v.extend_from_slice(payload);
    Ok(v)
}

/// Split a JPEG into (SOI + leading APPn segments, rest starting at the first non-APP marker).
pub fn split_after_app(jpg: &[u8]) -> Result<(&[u8], &[u8])> {
    let (segs, sos) = header_segments(jpg)?;
    let end = segs
        .iter()
        .find(|s| !(0xE0..=0xEF).contains(&s.marker))
        .map(|s| s.offset)
        .unwrap_or(sos);
    Ok((&jpg[..end], &jpg[end..]))
}

/// Image size from the SOF header, without decoding.
pub fn dimensions(jpg: &[u8]) -> Option<(usize, usize)> {
    let (segs, _) = header_segments(jpg).ok()?;
    let sof = segs.iter().find(|s| matches!(s.marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF))?;
    let d = &sof.data;
    (d.len() >= 5).then(|| (u16::from_be_bytes([d[3], d[4]]) as usize, u16::from_be_bytes([d[1], d[2]]) as usize))
}

/// Reassemble an ICC profile from APP2 "ICC_PROFILE" chunks.
pub fn icc_profile(segs: &[Segment]) -> Option<Vec<u8>> {
    let mut chunks: Vec<(u8, &[u8])> = segs
        .iter()
        .filter(|s| s.marker == APP2 && s.data.starts_with(b"ICC_PROFILE\0") && s.data.len() > 14)
        .map(|s| (s.data[12], &s.data[14..]))
        .collect();
    if chunks.is_empty() {
        return None;
    }
    chunks.sort_by_key(|c| c.0);
    Some(chunks.into_iter().flat_map(|c| c.1.iter().copied()).collect())
}

/// Compression settings of an existing JPEG, to re-encode "like the original" (ADR 0015).
#[derive(Clone, Debug)]
pub struct EncodeSettings {
    /// Quantization tables in natural order: [luma, chroma].
    pub tables: Option<[[u16; 64]; 2]>,
    /// Luma sampling factors (h, v) relative to chroma, e.g. (2, 1) = 4:2:2.
    pub sampling: (u8, u8),
    /// Single channel (grayscale) JPEG.
    pub grayscale: bool,
}

impl Default for EncodeSettings {
    fn default() -> Self {
        Self { tables: None, sampling: (1, 1), grayscale: false }
    }
}

impl EncodeSettings {
    /// Read DQT tables and SOF sampling factors from a JPEG.
    pub fn from_jpeg(jpg: &[u8]) -> Result<Self> {
        let (segs, _) = header_segments(jpg)?;
        let mut tables: [Option<[u16; 64]>; 4] = [None; 4];
        let mut sof: Option<&[u8]> = None;
        for s in &segs {
            match s.marker {
                DQT => {
                    let d = &s.data;
                    let mut i = 0;
                    while i < d.len() {
                        let pq = d[i] >> 4;
                        let tq = (d[i] & 0x0F) as usize;
                        i += 1;
                        let mut t = [0u16; 64];
                        for k in 0..64 {
                            let v = if pq == 0 {
                                let v = d.get(i).copied().unwrap_or(1) as u16;
                                i += 1;
                                v
                            } else {
                                let v = u16::from_be_bytes([d[i], d[i + 1]]);
                                i += 2;
                                v
                            };
                            t[ZIGZAG[k]] = v;
                        }
                        if tq < 4 {
                            tables[tq] = Some(t);
                        }
                    }
                }
                0xC0..=0xC2 => sof = Some(&s.data),
                _ => {}
            }
        }
        let sof = sof.ok_or_else(|| Error::Format("missing SOF".into()))?;
        let ncomp = sof[5] as usize;
        let comp = |c: usize| (sof[6 + 3 * c + 1], sof[6 + 3 * c + 2]); // (sampling byte, table id)
        let (s0, t0) = comp(0);
        let sampling = if ncomp >= 3 {
            let (s1, _) = comp(1);
            ((s0 >> 4) / (s1 >> 4).max(1), (s0 & 0xF) / (s1 & 0xF).max(1))
        } else {
            (1, 1)
        };
        let luma = tables[t0 as usize];
        let chroma = if ncomp >= 3 { tables[comp(1).1 as usize] } else { luma };
        Ok(Self {
            tables: match (luma, chroma) {
                (Some(l), Some(c)) => Some([l, c]),
                _ => None,
            },
            sampling,
            grayscale: ncomp == 1,
        })
    }
}

/// Decoded 8-bit image, interleaved RGB (3 channels) or gray (1 channel).
pub struct Decoded {
    pub width: usize,
    pub height: usize,
    pub channels: usize,
    pub pixels: Vec<u8>,
}

/// Decode a JPEG to 8-bit RGB (or gray for single-component JPEGs).
pub fn decode(jpg: &[u8]) -> Result<Decoded> {
    let (segs, sos) = header_segments(jpg)?;
    // Drop APPn segments the pixel decoder does not need. Some cameras (e.g. Sigma) write a
    // short non-Adobe APP14 that zune-jpeg rejects; a real Adobe APP14 is kept (color transform).
    let mut clean = vec![0xFF, SOI];
    for s in &segs {
        let is_app = (0xE0..=0xEF).contains(&s.marker);
        let adobe = s.marker == 0xEE && s.data.starts_with(b"Adobe") && s.data.len() >= 12;
        if !is_app || adobe {
            clean.extend(segment(s.marker, &s.data)?);
        }
    }
    clean.extend_from_slice(&jpg[sos..]);
    let jpg = clean.as_slice();
    let ncomp = segs
        .iter()
        .find(|s| matches!(s.marker, 0xC0..=0xC2))
        .map(|s| s.data[5])
        .unwrap_or(3);
    let cs = if ncomp == 1 { ColorSpace::Luma } else { ColorSpace::RGB };
    let opts = DecoderOptions::default()
        .jpeg_set_out_colorspace(cs)
        .set_max_width(1 << 16)
        .set_max_height(1 << 16);
    let mut dec = JpegDecoder::new_with_options(std::io::Cursor::new(jpg), opts);
    let pixels = dec.decode().map_err(|e| Error::Decode(format!("{e:?}")))?;
    let info = dec.info().ok_or_else(|| Error::Decode("no image info".into()))?;
    let (w, h) = (info.width as usize, info.height as usize);
    let channels = pixels.len() / (w * h).max(1);
    Ok(Decoded { width: w, height: h, channels, pixels })
}

/// Encode 8-bit RGB or gray pixels. Returns a bare JPEG (SOI, JFIF APP0, tables, scan, EOI).
pub fn encode(pixels: &[u8], width: usize, height: usize, channels: usize, settings: &EncodeSettings) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut enc = Encoder::new(&mut out, 95);
    if let Some([l, c]) = settings.tables {
        enc.set_quantization_tables(
            QuantizationTableType::Custom(Box::new(l)),
            QuantizationTableType::Custom(Box::new(c)),
        );
    }
    let (h, v) = settings.sampling;
    if channels == 3 {
        enc.set_sampling_factor(SamplingFactor::from_factors(h, v).unwrap_or(SamplingFactor::F_1_1));
    }
    enc.set_optimized_huffman_tables(true);
    let ct = if channels == 1 { ColorType::Luma } else { ColorType::Rgb };
    enc.encode(pixels, width as u16, height as u16, ct).map_err(|e| Error::Encode(e.to_string()))?;
    Ok(out)
}
