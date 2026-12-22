//! Transfer functions. Processing happens in the base image's own primaries with the sRGB
//! transfer curve (also used by Display P3), linear values relative to SDR white = 1.0.

use std::sync::OnceLock;

pub const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

#[inline]
pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

#[inline]
pub fn linear_to_srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// u8 sRGB -> linear lookup.
pub fn srgb_lut() -> &'static [f32; 256] {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    LUT.get_or_init(|| std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0)))
}

/// Linear [0,1] -> u8 sRGB with a 4096-entry table (fast path for encoding).
pub fn encode_u8(v: f32) -> u8 {
    static LUT: OnceLock<Vec<u8>> = OnceLock::new();
    const N: usize = 1 << 14;
    let lut = LUT.get_or_init(|| (0..N).map(|i| (linear_to_srgb(i as f32 / (N - 1) as f32) * 255.0 + 0.5) as u8).collect());
    let i = (v.clamp(0.0, 1.0) * (N - 1) as f32 + 0.5) as usize;
    lut[i]
}

#[inline]
pub fn luminance(p: [f32; 3]) -> f32 {
    LUMA[0] * p[0] + LUMA[1] * p[1] + LUMA[2] * p[2]
}
