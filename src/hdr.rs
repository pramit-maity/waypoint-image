//! Convert HDR transfer functions to display light before reducing precision.
use crate::{ColorStatus, Options, RgbaImage};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ToneMap {
    /// Compress highlights using the maximum linear source channel.
    #[default]
    Auto,
    /// Linear-light hard clipping for comparison.
    Clip,
    /// Return source transfer values quantized to 8 bits for inspection.
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transfer {
    Pq,
    Hlg,
    Linear,
    Srgb,
    Bt709,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mapper {
    transfer: Transfer,
    primaries: u16,
    mode: ToneMap,
    white: u16,
}
impl Mapper {
    pub fn new(primaries: u16, transfer: u16, o: Options) -> Option<Self> {
        let transfer = match transfer {
            16 => Transfer::Pq,
            18 => Transfer::Hlg,
            13 if matches!(primaries, 9 | 12) => Transfer::Srgb,
            1 | 14 | 15 if matches!(primaries, 9 | 12) => Transfer::Bt709,
            _ => return None,
        };
        Some(Self {
            transfer,
            primaries,
            mode: if matches!(transfer, Transfer::Srgb | Transfer::Bt709) {
                ToneMap::Clip
            } else {
                o.tone_map
            },
            white: o.sdr_white_nits.clamp(80, 500),
        })
    }
    pub fn linear(o: Options) -> Self {
        Self {
            transfer: Transfer::Linear,
            primaries: 1,
            mode: o.tone_map,
            white: 203,
        }
    }
    pub fn status(self) -> ColorStatus {
        if self.mode == ToneMap::Off {
            return ColorStatus::HdrUnmapped;
        }
        match self.transfer {
            Transfer::Pq => ColorStatus::PqToSrgb,
            Transfer::Hlg => ColorStatus::HlgToSrgb,
            Transfer::Linear => ColorStatus::LinearToSrgb,
            Transfer::Srgb | Transfer::Bt709 => ColorStatus::WideGamutToSrgb,
        }
    }
    pub fn convert(self, rgb: [f32; 3]) -> [u8; 3] {
        let rgb = rgb.map(|x| if x.is_finite() { x.max(0.) } else { 0. });
        if self.mode == ToneMap::Off {
            return rgb.map(byte);
        }
        let white = f32::from(self.white);
        let mut linear = match self.transfer {
            Transfer::Linear => rgb.map(|v| v.min(1e6)),
            Transfer::Pq => rgb.map(|x| pq(x) / white),
            Transfer::Srgb => rgb.map(|x| {
                if x <= 0.04045 {
                    x / 12.92
                } else {
                    ((x + 0.055) / 1.055).powf(2.4)
                }
            }),
            Transfer::Bt709 => rgb.map(|x| {
                if x < 0.081 {
                    x / 4.5
                } else {
                    ((x + 0.099) / 1.099).powf(1. / 0.45)
                }
            }),
            Transfer::Hlg => {
                let scene = rgb.map(hlg);
                // 1,000 nit reference display, gamma 1.2, zero black.
                let gain = 1000. / white
                    * (0.2627 * scene[0] + 0.6780 * scene[1] + 0.0593 * scene[2]).powf(0.2);
                scene.map(|s| s * gain)
            }
        };
        if self.mode == ToneMap::Auto {
            let peak = linear[0].max(linear[1]).max(linear[2]);
            let scale = shoulder(peak);
            linear = linear.map(|x| x * scale);
        }
        let [r, g, b] = linear;
        linear = match self.primaries {
            9 => [
                1.660491 * r - 0.587641 * g - 0.072850 * b,
                -0.124550 * r + 1.1329 * g - 0.008350 * b,
                -0.018151 * r - 0.100579 * g + 1.11873 * b,
            ],
            12 => [
                1.22494 * r - 0.22494 * g,
                -0.042057 * r + 1.042057 * g,
                -0.019638 * r - 0.078636 * g + 1.098274 * b,
            ],
            _ => linear,
        };
        linear.map(|x| {
            byte(if x <= 0.0031308 {
                12.92 * x
            } else {
                1.055 * x.powf(1. / 2.4) - 0.055
            })
        })
    }
    pub fn map8(self, image: &mut RgbaImage) {
        for p in image.pixels_mut() {
            let [r, g, b, _] = p.0;
            p.0[..3].copy_from_slice(&self.convert([r, g, b].map(|v| v as f32 / 255.)));
        }
    }
    pub fn pixel16(self, p: [u16; 4]) -> image::Rgba<u8> {
        let [r, g, b] = self.convert([p[0], p[1], p[2]].map(|x| x as f32 / 65535.));
        image::Rgba([r, g, b, ((u32::from(p[3]) + 128) / 257) as u8])
    }
}
pub(crate) fn byte(x: f32) -> u8 {
    (x.clamp(0., 1.) * 255.).round() as u8
}
// Reference-white tone mapping to SDR for nominal 1000-nit mastering.
// Use an analytical inverse for the quadratic Bézier, avoiding a sampled LUT.
// The control points in linear light are (1, .5), (1.65, .825), (1000/203, 1).
fn shoulder(peak: f32) -> f32 {
    const END: f32 = 1000. / 203.;
    if peak <= 1. {
        return 0.5;
    }
    if peak >= END {
        return 1. / peak;
    }
    let d = peak - 1.;
    let t = 2. * d / (1.3 + (1.69 + 4. * (END - 2.3) * d).sqrt());
    (0.5 + t * (0.65 - 0.15 * t)) / peak
}
// ST 2084 EOTF in cd/m².
fn pq(x: f32) -> f32 {
    let v = x.min(1.).powf(32. / 2523.);
    10000. * ((v - 3424. / 4096.).max(0.) / (2413. / 128. - 2392. / 128. * v)).powf(16384. / 2610.)
}
fn hlg(x: f32) -> f32 {
    if x <= 0.5 {
        x * x / 3.
    } else {
        (((x.min(1.) - 0.5599107) / 0.17883277).exp() + 0.28466892) / 12.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pq_reference_luminance() {
        for (v, nits) in [
            (0., 0.),
            (0.5080784, 100.),
            (0.5806889, 203.),
            (0.7518271, 1000.),
            (1., 10000.),
        ] {
            assert!((pq(v) - nits).abs() < 0.15, "{v}, {}", pq(v));
        }
    }
    #[test]
    fn hlg_white() {
        assert!((1000. * hlg(0.75).powf(1.2) - 203.).abs() < 0.5);
    }
    #[test]
    fn ramps_are_monotonic() {
        for t in [16, 18] {
            let m = Mapper::new(9, t, Options::default()).unwrap();
            let ramp: Vec<_> = (0..=4096)
                .map(|x| m.convert([x as f32 / 4096.; 3])[0])
                .collect();
            assert!(ramp.windows(2).all(|p| p[0] <= p[1]));
            assert_eq!(ramp[0], 0);
            assert!(ramp[4096] >= 250);
        }
    }
}
