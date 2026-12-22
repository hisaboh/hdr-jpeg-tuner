//! Time each step of opening an image in the app's detail view (preview size 1600 px):
//! decode, each effect's tone mapping, the similarity ranking and the JPEG encoding.
//! Usage: cargo run --release -p h2s-core --example preview_timing -- <jpg>...
use h2s_core::tmo::Method;
use h2s_core::{similarity, Source};
use std::collections::BTreeMap;
use std::time::Instant;

fn main() {
    let mut t: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut add = |k: &str, s: Instant| t.entry(k.to_string()).or_default().push(s.elapsed().as_secs_f64() * 1000.0);
    for path in std::env::args().skip(1) {
        let data = std::fs::read(&path).unwrap();
        let s = Instant::now();
        let src = Source::from_bytes(data).unwrap();
        let d = src.decode(Some(1600)).unwrap();
        add("0 decode (1600px)", s);
        let mut tms = Vec::new();
        for m in Method::DEFAULTS {
            let s = Instant::now();
            tms.push(d.tone_mapped(m));
            add(&format!("1 tone map: {}", m.id()), s);
        }
        let s = Instant::now();
        let (hdr, _) = d.hdr(1.0);
        let r = similarity::Reference::new(&hdr);
        for x in &tms {
            std::hint::black_box(r.score(x));
        }
        add("2 ranking (similarity, all)", s);
        let s = Instant::now();
        for x in &tms {
            let px = h2s_core::to_srgb_u8(x);
            std::hint::black_box(jpeg_encoder::Encoder::new(&mut Vec::new(), 90).encode(&px, x.w as u16, x.h as u16, jpeg_encoder::ColorType::Rgb).unwrap());
        }
        add("3 jpeg encode (all effects)", s);
    }
    println!("{:32} {:>8} {:>8} {:>8}", "step", "median", "min", "max");
    let mut total = 0.0;
    for (k, mut v) in t {
        v.sort_by(f64::total_cmp);
        let med = v[v.len() / 2];
        total += med;
        println!("{k:32} {med:8.0} {:8.0} {:8.0}  ms", v[0], v[v.len() - 1]);
    }
    println!("{:32} {total:8.0}  ms (sum of medians)", "total");
}
