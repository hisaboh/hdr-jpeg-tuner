//! Gain map size vs HDR accuracy: resolution (1/1, 1/2), chroma subsampling, RGB vs mono.
//! cargo run --release -p h2s-core --example gm_tradeoff -- sample/hdr/BF_00344.JPG ...
use h2s_core::image::{resize_area, Plane, Rgb};
use h2s_core::{jpeg, tmo::Method, uhdr, Settings, Source};

fn err(a: &Rgb, b: &Rgb) -> (f32, f32, f32) {
    let mut e: Vec<f32> = (0..3)
        .flat_map(|c| a.c[c].iter().zip(&b.c[c]).map(|(&x, &y)| ((x + 1.0 / 64.0) / (y + 1.0 / 64.0)).log2().abs()))
        .collect();
    let n = e.len() as f32;
    let mean = e.iter().sum::<f32>() / n;
    let over = e.iter().filter(|&&v| v > 0.1).count() as f32 / n * 100.0;
    let k = (n * 0.99) as usize;
    let p99 = *e.select_nth_unstable_by(k, |p, q| p.total_cmp(q)).1;
    (mean, p99, over)
}

fn main() {
    for path in std::env::args().skip(1) {
        let src = Source::from_bytes(std::fs::read(&path).unwrap()).unwrap();
        let d = src.decode(None).unwrap();
        let method: Method = std::env::var("METHOD").unwrap_or("mertens".into()).parse().unwrap();
        let (sdr, hdr) = d.render(&Settings { hdr_strength: 1.0, sdr: Some((method, 1.0)) });
        let px = h2s_core::to_srgb_u8(&sdr);
        let bs = jpeg::EncodeSettings::from_jpeg(src.container.primary_bytes()).unwrap();
        let base_jpg = jpeg::encode(&px, sdr.w, sdr.h, 3, &bs).unwrap();
        let base = uhdr::to_linear(&jpeg::decode(&base_jpg).unwrap());
        let gs = jpeg::EncodeSettings::from_jpeg(src.container.gainmap_bytes()).unwrap();
        println!("\n{path}: 元ファイル {:.1}MB（ゲインマップ {:.1}MB）, 新しいベース {:.1}MB",
            src.container.data.len() as f32 / 1e6, src.container.gainmap.len() as f32 / 1e6, base_jpg.len() as f32 / 1e6);
        println!("  {:<10} {:<6} {:<8} {:>9} {:>9} {:>8} {:>8} {:>10}", "解像度", "色", "間引き", "GM MB", "全体 MB", "平均段", "p99段", ">0.1段 %");
        for scale in [1usize, 2] {
            let (gm, gw, gh, meta) = uhdr::compute_gainmap(&base, &hdr, scale, d.meta.cap_max);
            let configs: Vec<(&str, bool, (u8, u8))> = if std::env::var("ORIG").is_ok() {
                if scale == 1 { vec![("RGB", false, (1, 1))] } else { vec![("RGB", false, (2, 1))] }
            } else {
                vec![("RGB", false, (1, 1)), ("RGB", false, (2, 1)), ("RGB", false, (2, 2)), ("白黒", true, (1, 1))]
            };
            for (label, mono, samp) in configs {
                let mut s = gs.clone();
                s.sampling = samp;
                let (bytes, planes) = if mono {
                    let g: Vec<u8> = gm.chunks(3).map(|p| ((p[0] as u32 * 2126 + p[1] as u32 * 7152 + p[2] as u32 * 722 + 5000) / 10000) as u8).collect();
                    s.grayscale = true;
                    let j = jpeg::encode(&g, gw, gh, 1, &s).unwrap();
                    let dd = jpeg::decode(&j).unwrap();
                    (j.len(), vec![Plane { w: gw, h: gh, d: dd.pixels.iter().map(|&v| v as f32 / 255.0).collect() }])
                } else {
                    let j = jpeg::encode(&gm, gw, gh, 3, &s).unwrap();
                    let dd = jpeg::decode(&j).unwrap();
                    let n = gw * gh;
                    (j.len(), (0..3).map(|c| Plane { w: gw, h: gh, d: (0..n).map(|i| dd.pixels[i * 3 + c] as f32 / 255.0).collect() }).collect())
                };
                let rec = uhdr::reconstruct_hdr(&base, &planes, &meta, 1.0);
                let (m, p, o) = err(&rec, &hdr);
                let samp_s = match (mono, samp) { (true, _) => "-", (_, (1, 1)) => "なし", (_, (2, 1)) => "4:2:2", _ => "4:2:0" };
                println!("  {:<10} {:<6} {:<8} {:>9.1} {:>9.1} {:>8.3} {:>8.3} {:>10.2}",
                    if scale == 1 { "フル" } else { "1/2" }, label, samp_s, bytes as f32 / 1e6, (base_jpg.len() + bytes) as f32 / 1e6, m, p, o);
            }
            let _ = resize_area; // keep import used
        }
    }
}
