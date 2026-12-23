//! Round-trip tests on the sample photos in `samples/` (part of the repository, so they also run in CI).
//! Encoded files must decode back to the target HDR (ADR 0001) and keep pixels when only
//! metadata changes (ADR 0005).

use h2s_core::image::Rgb;
use h2s_core::{tmo::Method, uhdr, ExportKind, Settings, Source};
use std::path::PathBuf;

fn sample(name: &str) -> Option<Vec<u8>> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples").join(name);
    Some(std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display())))
}

/// (mean, p99) of |log2 ratio| per channel value.
fn log_err(a: &Rgb, b: &Rgb) -> (f32, f32) {
    let mut e: Vec<f32> = (0..3)
        .flat_map(|c| a.c[c].iter().zip(&b.c[c]).map(|(&x, &y)| ((x + 1.0 / 64.0) / (y + 1.0 / 64.0)).log2().abs()))
        .collect();
    let mean = e.iter().sum::<f32>() / e.len() as f32;
    let k = (e.len() as f32 * 0.99) as usize;
    let (_, p99, _) = e.select_nth_unstable_by(k, |p, q| p.total_cmp(q));
    (mean, *p99)
}

#[test]
fn reencode_reconstructs_target_hdr() {
    let Some(data) = sample("BF_00319.JPG") else { return };
    let src = Source::from_bytes(data).unwrap();
    let d = src.decode(Some(1200)).unwrap();
    for (m, t, k) in [(Method::Mertens, 1.0, 1.0), (Method::Guided, 0.75, 1.25), (Method::Bt2390, 1.0, 0.5), (Method::Clear, 1.0, 1.0), (Method::FpShadow, 1.0, 1.0)] {
        let s = Settings { hdr_strength: k, sdr: Some((m, t)) };
        let (sdr, hdr) = d.render(&s);
        let px = h2s_core::to_srgb_u8(&sdr);
        let bytes = uhdr::encode(&px, sdr.w, sdr.h, &hdr, &uhdr::EncodeParams {
            original_primary: src.container.primary_bytes(),
            original_gainmap: Some(src.container.gainmap_bytes()),
            gainmap: uhdr::GainmapFormat::Full,
            cap_max: d.meta.cap_max * k,
        })
        .unwrap();
        let back = Source::from_bytes(bytes).unwrap();
        assert!((back.meta().cap_max - d.meta.cap_max * k).abs() < 1e-3);
        let db = back.decode(None).unwrap();
        let (rec, _) = db.hdr(1.0);
        let (mean, p99) = log_err(&rec, &hdr);
        assert!(mean < 0.03 && p99 < 0.15, "{m} t={t} k={k}: mean {mean} p99 {p99}");
    }
}

#[test]
fn metadata_only_keeps_pixels_and_copy_is_identical() {
    let Some(data) = sample("BF_00311.JPG") else { return };
    let src = Source::from_bytes(data.clone()).unwrap();
    assert_eq!(Settings::default().export_kind(), ExportKind::Copy);
    assert_eq!(src.export(&Settings::default(), Default::default()).unwrap(), data);

    let s = Settings { hdr_strength: 0.5, sdr: None };
    assert_eq!(s.export_kind(), ExportKind::Metadata);
    let out = Source::from_bytes(src.export(&s, Default::default()).unwrap()).unwrap();
    assert_eq!(out.container.primary_bytes().len(), out.container.primary.len());
    assert!((out.meta().cap_max - src.meta().cap_max * 0.5).abs() < 1e-4);
    assert!((out.meta().gain_max[0] - src.meta().gain_max[0] * 0.5).abs() < 1e-4);
    // the compressed image data of base and gain map are byte-identical
    let scan = |b: &[u8]| {
        let (_, sos) = h2s_core::jpeg::header_segments(b).unwrap();
        b[sos..].to_vec()
    };
    assert_eq!(scan(out.container.primary_bytes()), scan(src.container.primary_bytes()));
    assert_eq!(scan(out.container.gainmap_bytes()), scan(src.container.gainmap_bytes()));
    assert_eq!(out.container.others.len(), src.container.others.len());
}

#[test]
fn match_original_gainmap_format() {
    let Some(data) = sample("BF_00279.JPG") else { return };
    let src = Source::from_bytes(data).unwrap();
    let s = Settings { hdr_strength: 1.0, sdr: Some((Method::Bt2390, 1.0)) };
    let orig_gm = h2s_core::jpeg::EncodeSettings::from_jpeg(src.container.gainmap_bytes()).unwrap();
    let orig_dims = h2s_core::jpeg::dimensions(src.container.gainmap_bytes()).unwrap();
    for (fmt, dims, sampling) in [
        (uhdr::GainmapFormat::MatchOriginal, orig_dims, orig_gm.sampling),
        (uhdr::GainmapFormat::Full, h2s_core::jpeg::dimensions(src.container.primary_bytes()).unwrap(), (1, 1)),
    ] {
        let out = Source::from_bytes(src.export(&s, fmt).unwrap()).unwrap();
        let gm = out.container.gainmap_bytes();
        assert_eq!(h2s_core::jpeg::dimensions(gm).unwrap(), dims, "{fmt:?}");
        assert_eq!(h2s_core::jpeg::EncodeSettings::from_jpeg(gm).unwrap().sampling, sampling, "{fmt:?}");
    }
}

#[test]
fn sdr_only_is_the_primary_without_gainmap() {
    let Some(data) = sample("BF_00279.JPG") else { return };
    let sdr = uhdr::sdr_only(&data).unwrap();
    assert!(Source::from_bytes(sdr.clone()).is_err(), "no gain map left");
    let src = Source::from_bytes(data).unwrap();
    let a = h2s_core::jpeg::decode(&sdr).unwrap();
    let b = h2s_core::jpeg::decode(src.container.primary_bytes()).unwrap();
    assert_eq!((a.width, a.height), (b.width, b.height));
    assert!(a.pixels == b.pixels, "same pixels");
    assert!(sdr.windows(6).any(|w| w == b"Exif\0\0"), "Exif kept");
}
