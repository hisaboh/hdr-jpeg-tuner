use h2s_core::jpeg;
fn main() {
    let (w, h) = (64usize, 48usize);
    let mut px = vec![0u8; w * h * 3];
    for y in 0..h { for x in 0..w { let i = (y * w + x) * 3; px[i] = (x * 4) as u8; px[i + 1] = (y * 5) as u8; px[i + 2] = 128; } }
    for samp in [(1u8, 1u8), (2, 1), (2, 2)] {
        let s = jpeg::EncodeSettings { sampling: samp, ..Default::default() };
        let j = jpeg::encode(&px, w, h, 3, &s).unwrap();
        std::fs::write(format!("/private/tmp/claude-502/s/029647497845/scratchpad/sub_{}{}.jpg", samp.0, samp.1), &j).unwrap();
        let d = jpeg::decode(&j).unwrap();
        let e: f64 = d.pixels.iter().zip(&px).map(|(&a, &b)| (a as f64 - b as f64).abs()).sum::<f64>() / px.len() as f64;
        println!("{samp:?}: zune mean abs err {e:.2}");
    }
}
