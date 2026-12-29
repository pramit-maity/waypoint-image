//! Export complete canvases with SOURCE blending, preserving fractional delays.
use crate::{DecodedImage, Frame, Result, invalid};
use std::io::Write;

fn ratio(f: &Frame) -> Result<(u16, u16)> {
    let n = u64::from(f.delay_ms_num);
    let d = u64::from(f.delay_ms_den) * 1000;
    if d == 0 {
        return Err(invalid("missing frame time base"));
    }
    let (mut a, mut b) = (n, d);
    while b != 0 {
        (a, b) = (b, a % b)
    }
    let fit = |v: u64| {
        u16::try_from(v / a)
            .map_err(|_| invalid("frame delay cannot be represented exactly in APNG"))
    };
    Ok((fit(n)?, fit(d)?))
}

impl DecodedImage {
    /// Write a lossless animated PNG. All canvases must have the advertised
    /// dimensions and all delays must fit APNG's pair of 16-bit integers.
    pub fn write_apng(&self, out: impl Write) -> Result<()> {
        let plays = self
            .plays
            .ok_or_else(|| invalid("APNG export requires animation"))?;
        let count = u32::try_from(self.frames.len()).map_err(invalid)?;
        if count == 0
            || self
                .frames
                .iter()
                .any(|f| f.pixels.dimensions() != (self.width, self.height))
        {
            return Err(invalid("inconsistent animation canvases"));
        }
        let delays = self.frames.iter().map(ratio).collect::<Result<Vec<_>>>()?;
        let mut enc = png::Encoder::new(out, self.width, self.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_animated(count, plays).map_err(invalid)?;
        enc.set_compression(png::Compression::Balanced);
        let mut png = enc.write_header().map_err(invalid)?;
        for (frame, (num, den)) in self.frames.iter().zip(delays) {
            png.set_frame_delay(num, den).map_err(invalid)?;
            png.write_image_data(frame.rgba()).map_err(invalid)?;
        }
        png.finish().map_err(invalid)
    }
}
