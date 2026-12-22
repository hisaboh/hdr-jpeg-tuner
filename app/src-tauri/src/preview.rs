//! Preview-size images for the detail view (ADR 0004, 0017) and thumbnails.

use h2s_core::image::{resize_area, Plane, Rgb};
use h2s_core::{similarity, tmqi};
use h2s_core::{jpeg, tmo, Decoded, Method, Source};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// Long side of the detail previews.
pub const PREVIEW_SIDE: usize = 1600;
/// Long side used to rank candidates (ADR 0009).
const RANK_SIDE: usize = 1024;
const THUMB_SIDE: usize = 400;
// each preview keeps up to 10 tone-mapped images (~20 MB each)
const CACHE_LEN: usize = 3;

pub struct Preview {
    pub decoded: Decoded,
    tm: Vec<(Method, OnceLock<Rgb>)>,
    exif: Option<Vec<u8>>,
    jpegs: Mutex<HashMap<String, Arc<Vec<u8>>>>,
    ranking: Mutex<HashMap<u32, Vec<RankItem>>>,
    structure: Mutex<HashMap<u32, Vec<RankItem>>>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct RankItem {
    /// "camera" or a method id ("mertens").
    pub method: String,
    /// Score, higher = more alike: minus the difference (`ranking`) or the structural fidelity (`structure`).
    pub q: f64,
}

impl Preview {
    pub fn load(data: &[u8]) -> Result<Self, String> {
        let src = Source::from_bytes(data.to_vec()).map_err(|e| e.to_string())?;
        let mut decoded = src.decode(Some(PREVIEW_SIDE)).map_err(|e| e.to_string())?;
        // keep the gain map no larger than the preview (memory)
        let (w, h) = (decoded.base.w, decoded.base.h);
        for p in &mut decoded.gainmap {
            if p.w > w || p.h > h {
                *p = resize_area(p, w.min(p.w), h.min(p.h));
            }
        }
        let tm = Method::DEFAULTS.iter().map(|&m| (m, OnceLock::new())).collect();
        Ok(Self { decoded, tm, exif: exif_payload(src.container.primary_bytes()), jpegs: Mutex::default(), ranking: Mutex::default(), structure: Mutex::default() })
    }

    /// Tone-mapped SDR at 100 % for a method.
    pub fn tone_mapped(&self, m: Method) -> &Rgb {
        let cell = &self.tm.iter().find(|(x, _)| *x == m).expect("method").1;
        cell.get_or_init(|| self.decoded.tone_mapped(m))
    }

    /// SDR preview: None = camera SDR, else method blended at strength t (%).
    pub fn sdr_jpeg(&self, method: Option<Method>, t: u32) -> Result<Arc<Vec<u8>>, String> {
        let key = format!("{}/{t}", method.map(|m| m.id()).unwrap_or("camera"));
        if let Some(j) = self.jpegs.lock().unwrap().get(&key) {
            return Ok(j.clone());
        }
        let img = match method {
            Some(m) if t > 0 => {
                let tm = self.tone_mapped(m);
                if t == 100 { tm.clone() } else { tmo::blend_strength(&self.decoded.base, tm, t as f32 / 100.0) }
            }
            _ => self.decoded.base.clone(),
        };
        let px = h2s_core::to_srgb_u8(&img);
        let jpg = Arc::new(encode_with_exif(&px, img.w, img.h, self.exif.as_deref())?);
        let mut cache = self.jpegs.lock().unwrap();
        if cache.len() > 40 {
            cache.clear();
        }
        cache.insert(key, jpg.clone());
        Ok(jpg)
    }

    /// Camera SDR + methods at 100 %, ordered by similarity to the HDR at strength hdr % (ADR 0009, 0017).
    pub fn ranking(&self, hdr: u32) -> Vec<RankItem> {
        self.rank_by(&self.ranking, hdr, |hdr_img| {
            let r = similarity::Reference::new(hdr_img);
            Box::new(move |sdr| r.score(sdr))
        })
    }

    /// Same candidates, ordered by how well the HDR's structure (local contrast and detail) is
    /// kept: TMQI's structural fidelity S, without its naturalness term (ADR 0009).
    pub fn structure(&self, hdr: u32) -> Vec<RankItem> {
        self.rank_by(&self.structure, hdr, |hdr_img| {
            let r = tmqi::Reference::new(hdr_img);
            Box::new(move |sdr| r.score(sdr).s)
        })
    }

    /// Score every candidate against the HDR (both at RANK_SIDE), best first; cached per strength.
    fn rank_by(
        &self,
        cache: &Mutex<HashMap<u32, Vec<RankItem>>>,
        hdr: u32,
        reference: impl FnOnce(&Rgb) -> Box<dyn Fn(&Rgb) -> f64>,
    ) -> Vec<RankItem> {
        if let Some(r) = cache.lock().unwrap().get(&hdr) {
            return r.clone();
        }
        let small = |img: &Rgb| {
            let s = RANK_SIDE as f32 / img.w.max(img.h) as f32;
            if s >= 1.0 {
                return img.clone();
            }
            let (w, h) = (((img.w as f32 * s).round() as usize).max(1), ((img.h as f32 * s).round() as usize).max(1));
            img.map_planes(|p| resize_area(p, w, h))
        };
        let (hdr_img, _) = self.decoded.hdr(hdr as f32 / 100.0);
        let score = reference(&small(&hdr_img));
        drop(hdr_img);
        let mut items = vec![RankItem { method: "camera".into(), q: score(&small(&self.decoded.base)) }];
        for m in Method::DEFAULTS {
            items.push(RankItem { method: m.id().into(), q: score(&small(self.tone_mapped(m))) });
        }
        items.sort_by(|a, b| b.q.total_cmp(&a.q));
        cache.lock().unwrap().insert(hdr, items.clone());
        items
    }
}

/// Small LRU of previews; concurrent requests for the same image share one load.
#[derive(Default)]
pub struct PreviewCache {
    entries: Mutex<Vec<(usize, Arc<OnceLock<Result<Arc<Preview>, String>>>)>>,
}

impl PreviewCache {
    pub fn get(&self, index: usize, load: impl FnOnce() -> Result<Preview, String>) -> Result<Arc<Preview>, String> {
        let cell = {
            let mut e = self.entries.lock().unwrap();
            let cell = match e.iter().position(|(i, _)| *i == index) {
                Some(p) => e.remove(p).1,
                None => Arc::new(OnceLock::new()),
            };
            e.insert(0, (index, cell.clone()));
            e.truncate(CACHE_LEN);
            cell
        };
        cell.get_or_init(|| load().map(Arc::new)).clone()
    }
}

/// Thumbnail JPEG: from the embedded preview image when there is one (fast), else the base.
pub fn thumbnail(src: &Source) -> Result<Vec<u8>, String> {
    let c = &src.container;
    let candidates = c.others.iter().map(|(r, _)| &c.data[r.clone()]).chain(std::iter::once(c.primary_bytes()));
    let mut decoded = None;
    for jpg in candidates {
        if let Ok(d) = jpeg::decode(jpg) {
            if d.width.max(d.height) >= THUMB_SIDE && d.channels == 3 {
                decoded = Some(d);
                break;
            }
        }
    }
    let d = decoded.ok_or("サムネイルを作れません")?;
    let s = THUMB_SIDE as f32 / d.width.max(d.height) as f32;
    let (w, h) = (((d.width as f32 * s).round() as usize).max(1), ((d.height as f32 * s).round() as usize).max(1));
    let n = d.width * d.height;
    let planes: Vec<Plane> = (0..3)
        .map(|c| resize_area(&Plane { w: d.width, h: d.height, d: (0..n).map(|i| d.pixels[i * 3 + c] as f32).collect() }, w, h))
        .collect();
    let mut px = vec![0u8; w * h * 3];
    for (i, o) in px.chunks_mut(3).enumerate() {
        for c in 0..3 {
            o[c] = planes[c].d[i].round().clamp(0.0, 255.0) as u8;
        }
    }
    encode_with_exif(&px, w, h, exif_payload(c.primary_bytes()).as_deref())
}

/// Camera SDR for the GPU view without decoding anything: the preview image the camera stored in
/// the file, when it is at least as large as our previews and has the photo's shape. It gets the
/// original's Exif, so the browser turns it like the photo (the stored preview has none).
/// None: make it from the base instead (`Preview::sdr_jpeg`).
pub fn embedded_preview(src: &Source) -> Option<Vec<u8>> {
    let c = &src.container;
    let (pw, ph) = jpeg::dimensions(c.primary_bytes())?;
    let jpg = c
        .others
        .iter()
        .map(|(r, _)| &c.data[r.clone()])
        .filter_map(|j| jpeg::dimensions(j).map(|(w, h)| (j, w, h)))
        .filter(|&(_, w, h)| w.max(h) >= PREVIEW_SIDE && (w as f64 / h as f64 - pw as f64 / ph as f64).abs() < 0.01 * pw as f64 / ph as f64)
        .max_by_key(|&(_, w, h)| w * h)?
        .0;
    let Some(exif) = exif_payload(c.primary_bytes()) else { return Some(jpg.to_vec()) };
    let (_, rest) = jpeg::split_after_app(jpg).ok()?;
    let mut out = vec![0xFF, jpeg::SOI];
    out.extend(jpeg::segment(jpeg::APP1, &exif).ok()?);
    out.extend_from_slice(rest);
    Some(out)
}

/// The Exif APP1 payload of a JPEG (kept in previews so the orientation matches the original).
/// Full-resolution SDR for looking at details (zoomed detail view). Camera SDR: the base image
/// as it is; a method: rendered like the export (memory as for one export, ADR 0018).
pub fn full_sdr_jpeg(data: &[u8], method: Option<Method>, t: u32) -> Result<Vec<u8>, String> {
    let m = match method {
        Some(m) if t > 0 => m,
        _ => return h2s_core::uhdr::sdr_only(data).map_err(|e| e.to_string()),
    };
    let src = Source::from_bytes(data.to_vec()).map_err(|e| e.to_string())?;
    let exif = exif_payload(src.container.primary_bytes());
    let d = src.decode(None).map_err(|e| e.to_string())?;
    let tm = d.tone_mapped(m);
    let img = if t == 100 { tm } else { tmo::blend_strength(&d.base, &tm, t as f32 / 100.0) };
    drop(d);
    let px = h2s_core::to_srgb_u8(&img);
    encode_with_exif(&px, img.w, img.h, exif.as_deref())
}

/// Exif orientation of a JPEG (1–8; 1 when absent). 5–8 mean the picture is turned a quarter
/// turn, so the shown width and height are swapped.
pub fn orientation(jpg: &[u8]) -> u16 {
    exif_payload(jpg).and_then(|e| exif_orientation(&e)).filter(|o| (1..=8).contains(o)).unwrap_or(1)
}

fn exif_orientation(exif: &[u8]) -> Option<u16> {
    let t = exif.strip_prefix(b"Exif\0\0")?;
    let le = match t.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |o: usize| t.get(o..o + 2).map(|b| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) });
    let u32_at = |o: usize| t.get(o..o + 4).map(|b| if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) });
    let ifd = u32_at(4)? as usize;
    let n = u16_at(ifd)? as usize;
    (0..n).map(|k| ifd + 2 + 12 * k).find(|&e| u16_at(e) == Some(0x0112)).and_then(|e| u16_at(e + 8))
}

/// The gain map JPEG with the original's Exif added, so the browser turns it like the photo
/// (the GPU view puts the two on top of each other).
pub fn gainmap_with_exif(file_primary: &[u8], gainmap: &[u8]) -> Result<Vec<u8>, String> {
    let Some(exif) = exif_payload(file_primary) else { return Ok(gainmap.to_vec()) };
    let mut out = vec![0xFF, jpeg::SOI];
    out.extend(jpeg::segment(jpeg::APP1, &exif).map_err(|e| e.to_string())?);
    out.extend_from_slice(gainmap.get(2..).ok_or("bad gain map")?);
    Ok(out)
}

fn exif_payload(jpg: &[u8]) -> Option<Vec<u8>> {
    let (segs, _) = jpeg::header_segments(jpg).ok()?;
    segs.into_iter().find(|s| s.marker == jpeg::APP1 && s.data.starts_with(b"Exif\0\0")).map(|s| s.data.to_vec())
}

fn encode_with_exif(px: &[u8], w: usize, h: usize, exif: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let jpg = jpeg::encode(px, w, h, 3, &jpeg::EncodeSettings::default()).map_err(|e| e.to_string())?;
    let Some(exif) = exif else { return Ok(jpg) };
    let (_, rest) = jpeg::split_after_app(&jpg).map_err(|e| e.to_string())?;
    let mut out = vec![0xFF, jpeg::SOI];
    out.extend(jpeg::segment(jpeg::APP1, exif).map_err(|e| e.to_string())?);
    out.extend_from_slice(rest);
    Ok(out)
}
