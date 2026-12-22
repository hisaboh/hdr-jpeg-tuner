//! Gain map metadata: Adobe/Google XMP (`hdrgm:*`) and ISO 21496-1 binary.

use crate::{Error, Result};

pub const XMP_NS: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
pub const ISO_URN: &[u8] = b"urn:iso:std:iso:ts:21496:-1\0";

/// Gain map metadata in "XMP terms" (log2 values, per channel).
#[derive(Clone, Debug, PartialEq)]
pub struct GainMapMeta {
    pub gain_min: [f32; 3],
    pub gain_max: [f32; 3],
    pub gamma: [f32; 3],
    pub offset_sdr: [f32; 3],
    pub offset_hdr: [f32; 3],
    /// log2 headroom at which the gain map starts to apply (base headroom).
    pub cap_min: f32,
    /// log2 headroom at which the gain map applies fully (alternate headroom).
    pub cap_max: f32,
    pub base_is_hdr: bool,
    pub use_base_color_space: bool,
}

impl Default for GainMapMeta {
    fn default() -> Self {
        Self {
            gain_min: [0.0; 3],
            gain_max: [1.0; 3],
            gamma: [1.0; 3],
            offset_sdr: [1.0 / 64.0; 3],
            offset_hdr: [1.0 / 64.0; 3],
            cap_min: 0.0,
            cap_max: 1.0,
            base_is_hdr: false,
            use_base_color_space: true,
        }
    }
}

impl GainMapMeta {
    pub fn is_single_channel(&self) -> bool {
        let eq = |a: &[f32; 3]| a[0] == a[1] && a[1] == a[2];
        eq(&self.gain_min) && eq(&self.gain_max) && eq(&self.gamma) && eq(&self.offset_sdr) && eq(&self.offset_hdr)
    }

    /// Scale the gain (in stops) and the headroom by `k` (ADR 0005).
    pub fn scaled(&self, k: f32) -> Self {
        let s = |a: [f32; 3]| a.map(|v| v * k);
        Self {
            gain_min: s(self.gain_min),
            gain_max: s(self.gain_max),
            cap_min: self.cap_min * k,
            // k = 0 (no HDR boost): keep the headroom range non-empty; decoders divide by it
            cap_max: (self.cap_max * k).max(self.cap_min * k + 0.01),
            ..self.clone()
        }
    }

    // ----------------------------------------------------------------- XMP

    /// Parse `hdrgm:*` from an XMP packet. Returns None when there is no GainMapMax.
    pub fn from_xmp(x: &str) -> Option<Self> {
        if !x.contains("GainMapMax") {
            return None;
        }
        let d = Self::default();
        let base_is_hdr = xmp_attr(x, "BaseRenditionIsHDR").map(|v| v.eq_ignore_ascii_case("true")).unwrap_or(false);
        Some(Self {
            gain_min: xmp_vals(x, "GainMapMin").unwrap_or(d.gain_min),
            gain_max: xmp_vals(x, "GainMapMax").unwrap_or(d.gain_max),
            gamma: xmp_vals(x, "Gamma").unwrap_or(d.gamma),
            offset_sdr: xmp_vals(x, "OffsetSDR").unwrap_or(d.offset_sdr),
            offset_hdr: xmp_vals(x, "OffsetHDR").unwrap_or(d.offset_hdr),
            cap_min: xmp_vals(x, "HDRCapacityMin").map(|v| v[0]).unwrap_or(0.0),
            cap_max: xmp_vals(x, "HDRCapacityMax").map(|v| v[0]).unwrap_or(d.cap_max),
            base_is_hdr,
            use_base_color_space: true,
        })
    }

    /// XMP packet for the gain map image (APP1 payload including the namespace header).
    pub fn to_xmp(&self) -> Vec<u8> {
        let li = |v: &[f32; 3]| v.iter().map(|x| format!("<rdf:li>{}</rdf:li>", fmt(*x))).collect::<String>();
        let x = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="jpeg-h2s">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/"
   hdrgm:Version="1.0" hdrgm:BaseRenditionIsHDR="{bih}"
   hdrgm:HDRCapacityMin="{cmin}" hdrgm:HDRCapacityMax="{cmax}">
   <hdrgm:GainMapMin><rdf:Seq>{gmin}</rdf:Seq></hdrgm:GainMapMin>
   <hdrgm:GainMapMax><rdf:Seq>{gmax}</rdf:Seq></hdrgm:GainMapMax>
   <hdrgm:Gamma><rdf:Seq>{gam}</rdf:Seq></hdrgm:Gamma>
   <hdrgm:OffsetSDR><rdf:Seq>{osdr}</rdf:Seq></hdrgm:OffsetSDR>
   <hdrgm:OffsetHDR><rdf:Seq>{ohdr}</rdf:Seq></hdrgm:OffsetHDR>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#,
            bih = if self.base_is_hdr { "True" } else { "False" },
            cmin = fmt(self.cap_min),
            cmax = fmt(self.cap_max),
            gmin = li(&self.gain_min),
            gmax = li(&self.gain_max),
            gam = li(&self.gamma),
            osdr = li(&self.offset_sdr),
            ohdr = li(&self.offset_hdr),
        );
        [XMP_NS, x.as_bytes()].concat()
    }

    // ----------------------------------------------------------------- ISO 21496-1

    /// Parse the ISO 21496-1 payload (after the URN). Returns Ok(None) for a version-only block.
    pub fn from_iso(p: &[u8]) -> Result<Option<Self>> {
        let mut r = Reader { p, i: 0 };
        let min_version = r.u16()?;
        let _writer_version = r.u16()?;
        if min_version != 0 {
            return Err(Error::Unsupported(format!("ISO 21496-1 minimum_version {min_version}")));
        }
        if p.len() <= 4 {
            return Ok(None);
        }
        let flags = r.u8()?;
        let multi = flags & 0x80 != 0;
        let use_base = flags & 0x40 != 0;
        let backward = flags & 0x04 != 0;
        let common = flags & 0x08 != 0;
        let nch = if multi { 3 } else { 1 };
        let mut m = Self { use_base_color_space: use_base, base_is_hdr: backward, ..Self::default() };
        if common {
            let d = r.u32()? as f64;
            let frac = |n: f64| (n / d) as f32;
            m.cap_min = frac(r.u32()? as f64);
            m.cap_max = frac(r.u32()? as f64);
            for c in 0..nch {
                m.gain_min[c] = frac(r.i32()? as f64);
                m.gain_max[c] = frac(r.i32()? as f64);
                m.gamma[c] = frac(r.u32()? as f64);
                m.offset_sdr[c] = frac(r.i32()? as f64);
                m.offset_hdr[c] = frac(r.i32()? as f64);
            }
        } else {
            m.cap_min = r.ufrac()?;
            m.cap_max = r.ufrac()?;
            for c in 0..nch {
                m.gain_min[c] = r.ifrac()?;
                m.gain_max[c] = r.ifrac()?;
                m.gamma[c] = r.ufrac()?;
                m.offset_sdr[c] = r.ifrac()?;
                m.offset_hdr[c] = r.ifrac()?;
            }
        }
        if !multi {
            for a in [&mut m.gain_min, &mut m.gain_max, &mut m.gamma, &mut m.offset_sdr, &mut m.offset_hdr] {
                a[1] = a[0];
                a[2] = a[0];
            }
        }
        if backward {
            // In ISO terms base/alternate are swapped when the base is HDR.
            std::mem::swap(&mut m.offset_sdr, &mut m.offset_hdr);
        }
        Ok(Some(m))
    }

    /// ISO 21496-1 APP2 payload (including the URN) for the gain map image.
    pub fn to_iso(&self) -> Vec<u8> {
        const DEN: f32 = 100_000.0;
        let multi = !self.is_single_channel();
        let mut p = Vec::with_capacity(128);
        p.extend_from_slice(ISO_URN);
        p.extend_from_slice(&0u16.to_be_bytes());
        p.extend_from_slice(&0u16.to_be_bytes());
        let flags = (if multi { 0x80 } else { 0 }) | (if self.use_base_color_space { 0x40 } else { 0 });
        p.push(flags);
        let ufrac = |p: &mut Vec<u8>, v: f32| {
            p.extend_from_slice(&((v.max(0.0) * DEN).round() as u32).to_be_bytes());
            p.extend_from_slice(&(DEN as u32).to_be_bytes());
        };
        let ifrac = |p: &mut Vec<u8>, v: f32| {
            p.extend_from_slice(&((v * DEN).round() as i32).to_be_bytes());
            p.extend_from_slice(&(DEN as u32).to_be_bytes());
        };
        ufrac(&mut p, self.cap_min);
        ufrac(&mut p, self.cap_max);
        for c in 0..(if multi { 3 } else { 1 }) {
            ifrac(&mut p, self.gain_min[c]);
            ifrac(&mut p, self.gain_max[c]);
            ufrac(&mut p, self.gamma[c]);
            ifrac(&mut p, self.offset_sdr[c]);
            ifrac(&mut p, self.offset_hdr[c]);
        }
        p
    }
}

/// Version-only ISO 21496-1 block for the primary image.
pub fn iso_version_only() -> Vec<u8> {
    [ISO_URN, &[0, 0, 0, 0]].concat()
}

/// Primary-image XMP: hdrgm version + GContainer directory (Android Ultra HDR v1).
pub fn primary_xmp(gainmap_len: usize) -> Vec<u8> {
    let x = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="jpeg-h2s">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:Container="http://ns.google.com/photos/1.0/container/"
    xmlns:Item="http://ns.google.com/photos/1.0/container/item/"
    xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/"
   hdrgm:Version="1.0">
   <Container:Directory>
    <rdf:Seq>
     <rdf:li rdf:parseType="Resource">
      <Container:Item Item:Semantic="Primary" Item:Mime="image/jpeg"/>
     </rdf:li>
     <rdf:li rdf:parseType="Resource">
      <Container:Item Item:Semantic="GainMap" Item:Mime="image/jpeg" Item:Length="{gainmap_len}"/>
     </rdf:li>
    </rdf:Seq>
   </Container:Directory>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#
    );
    [XMP_NS, x.as_bytes()].concat()
}

fn fmt(v: f32) -> String {
    let s = format!("{:.6}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" { "0".into() } else { s.into() }
}

/// `hdrgm:Key="value"` attribute.
fn xmp_attr<'a>(x: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("hdrgm:{key}=\"");
    let i = x.find(&pat)? + pat.len();
    let j = x[i..].find('"')?;
    Some(&x[i..i + j])
}

/// Attribute (single value) or element with `<rdf:li>` values (1 or 3).
fn xmp_vals(x: &str, key: &str) -> Option<[f32; 3]> {
    if let Some(v) = xmp_attr(x, key) {
        let v: f32 = v.trim().parse().ok()?;
        return Some([v; 3]);
    }
    let open = format!("<hdrgm:{key}>");
    let close = format!("</hdrgm:{key}>");
    let i = x.find(&open)? + open.len();
    let j = x[i..].find(&close)? + i;
    let body = &x[i..j];
    let vals: Vec<f32> = body
        .split("<rdf:li>")
        .skip(1)
        .filter_map(|s| s.split("</rdf:li>").next()?.trim().parse().ok())
        .collect();
    match vals.len() {
        1 => Some([vals[0]; 3]),
        3 => Some([vals[0], vals[1], vals[2]]),
        _ => {
            // element containing a plain value
            let v: f32 = body.trim().parse().ok()?;
            Some([v; 3])
        }
    }
}

struct Reader<'a> {
    p: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        let b = self.p.get(self.i..self.i + N).ok_or_else(|| Error::Format("truncated ISO 21496-1 metadata".into()))?;
        self.i += N;
        Ok(b.try_into().unwrap())
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take::<1>()?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.take()?))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.take()?))
    }
    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_be_bytes(self.take()?))
    }
    fn ufrac(&mut self) -> Result<f32> {
        let n = self.u32()? as f64;
        let d = self.u32()?.max(1) as f64;
        Ok((n / d) as f32)
    }
    fn ifrac(&mut self) -> Result<f32> {
        let n = self.i32()? as f64;
        let d = self.u32()?.max(1) as f64;
        Ok((n / d) as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_roundtrip_single_and_multi() {
        let m = GainMapMeta { gain_min: [-0.25; 3], gain_max: [2.5; 3], cap_max: 2.5, ..Default::default() };
        let iso = m.to_iso();
        let back = GainMapMeta::from_iso(&iso[ISO_URN.len()..]).unwrap().unwrap();
        assert!((back.gain_max[2] - 2.5).abs() < 1e-5 && (back.offset_hdr[0] - 1.0 / 64.0).abs() < 1e-5);
        let m2 = GainMapMeta { gain_max: [1.0, 2.0, 3.0], ..m.clone() };
        let back2 = GainMapMeta::from_iso(&m2.to_iso()[ISO_URN.len()..]).unwrap().unwrap();
        assert_eq!(back2.gain_max, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn xmp_roundtrip() {
        let m = GainMapMeta { gain_min: [-0.1; 3], gain_max: [1.30916; 3], cap_max: 1.30916, ..Default::default() };
        let x = String::from_utf8(m.to_xmp()[XMP_NS.len()..].to_vec()).unwrap();
        let back = GainMapMeta::from_xmp(&x).unwrap();
        assert!((back.gain_max[0] - 1.30916).abs() < 1e-5 && (back.cap_max - 1.30916).abs() < 1e-5);
    }

    #[test]
    fn xmp_sigma_style() {
        let x = r#"hdrgm:Version="1.0"  hdrgm:BaseRenditionIsHDR="False"  hdrgm:OffsetSDR="0.015625"  hdrgm:OffsetHDR="0.015625"  hdrgm:HDRCapacityMin="0"  hdrgm:HDRCapacityMax="1.30916">   <hdrgm:GainMapMin>    <rdf:Seq>     <rdf:li>-0.00002623</rdf:li>     <rdf:li>-0.00002623</rdf:li>     <rdf:li>-0.00002623</rdf:li>    </rdf:Seq>   </hdrgm:GainMapMin>   <hdrgm:GainMapMax>    <rdf:Seq>     <rdf:li>1.30916</rdf:li>     <rdf:li>1.30916</rdf:li>     <rdf:li>1.30916</rdf:li>    </rdf:Seq>   </hdrgm:GainMapMax>"#;
        let m = GainMapMeta::from_xmp(x).unwrap();
        assert!((m.gain_min[0] + 0.00002623).abs() < 1e-9);
        assert!((m.cap_max - 1.30916).abs() < 1e-6);
        assert_eq!(m.gamma, [1.0; 3]);
    }
}
