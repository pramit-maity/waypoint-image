//! Keep the animation canvas at 16 bits per channel until each frame is displayed.
use crate::{DecodedImage, Error, Format, Frame, Options, Result, RgbaImage, delay, invalid};
use image::metadata::Orientation;
use png::{BitDepth, BlendOp, DisposeOp};
use std::io::Cursor;

type Pixel = [u16; 4];

fn sample(p: &[u8]) -> Pixel {
    let at = |i: usize| u16::from_be_bytes([p[i], p[i + 1]]);
    match p.len() {
        2 => [at(0), at(0), at(0), 65535],
        4 => [at(0), at(0), at(0), at(2)],
        6 => [at(0), at(2), at(4), 65535],
        8 => [at(0), at(2), at(4), at(6)],
        _ => unreachable!(),
    }
}

fn over(src: Pixel, dst: Pixel) -> Pixel {
    if src[3] == 0 {
        return dst;
    }
    let s = u64::from(src[3]) * 65535;
    let d = u64::from(dst[3]) * u64::from(65535 - src[3]);
    let sum = s + d;
    let mut p = [0; 4];
    for c in 0..3 {
        p[c] = ((u64::from(src[c]) * s + u64::from(dst[c]) * d + sum / 2) / sum) as u16;
    }
    p[3] = ((sum + 32767) / 65535) as u16;
    p
}

fn display(p: Pixel) -> image::Rgba<u8> {
    image::Rgba(p.map(|s| ((u32::from(s) + 128) / 257) as u8))
}

pub(super) fn decode(
    input: &[u8],
    orientation: Orientation,
    o: Options,
    mapper: Option<crate::hdr::Mapper>,
) -> Result<DecodedImage> {
    let display = |p| mapper.map_or_else(|| display(p), |m| m.pixel16(p));
    let mut decoder = png::Decoder::new(Cursor::new(input));
    decoder.set_transformations(png::Transformations::EXPAND);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_ignore_text_chunk(true);
    let mut r = decoder.read_info().map_err(invalid)?;
    let (w, h) = r.info().size();
    let anim = r
        .info()
        .animation_control
        .ok_or_else(|| invalid("missing APNG animation"))?;
    let count = if o.first_only {
        1
    } else {
        anim.num_frames as usize
    };
    o.limits.check(w, h, count)?;
    let len = r.output_buffer_size().ok_or(Error::Limit("APNG buffer"))?;
    if len as u64 > o.limits.codec().max_alloc.unwrap() {
        return Err(Error::Limit("APNG working image"));
    }
    let mut buf = vec![0; len];
    let mut canvas = vec![[0u16; 4]; w as usize * h as usize];
    let mut frames = Vec::with_capacity(count);
    // An IDAT poster outside the animation is never its initial backdrop.
    if r.info().frame_control.is_none() {
        r.next_frame_info().map_err(invalid)?;
    }
    for _ in 0..count {
        let out = r.next_frame(&mut buf).map_err(invalid)?;
        let f = r
            .info()
            .frame_control
            .ok_or_else(|| invalid("missing APNG control"))?;
        if out.bit_depth != BitDepth::Sixteen
            || (f.width, f.height) != (out.width, out.height)
            || f.width > w
            || f.height > h
            || f.x_offset > w - f.width
            || f.y_offset > h - f.height
        {
            return Err(invalid("invalid APNG subframe"));
        }
        let channels = out.color_type.samples();
        let stride = if r.info().interlaced {
            w as usize * channels * 2
        } else {
            out.line_size
        };
        let mut pixels = RgbaImage::from_fn(w, h, |x, y| {
            display(canvas[y as usize * w as usize + x as usize])
        });
        for y in 0..f.height {
            let start = y as usize * stride;
            let row = buf
                .get(start..start + out.line_size)
                .ok_or_else(|| invalid("short APNG row"))?;
            for (x, raw) in row.chunks_exact(channels * 2).enumerate() {
                let x = x as u32 + f.x_offset;
                let y = y + f.y_offset;
                let old = &mut canvas[y as usize * w as usize + x as usize];
                let src = sample(raw);
                let pixel = if f.blend_op == BlendOp::Source {
                    src
                } else {
                    over(src, *old)
                };
                pixels[(x, y)] = display(pixel);
                // Updating only the covered area also implements PREVIOUS without a second canvas.
                match f.dispose_op {
                    DisposeOp::None => *old = pixel,
                    DisposeOp::Background => *old = [0; 4],
                    DisposeOp::Previous => (),
                }
            }
        }
        let rate = if f.delay_den == 0 { 100 } else { f.delay_den };
        let (num, den) = delay(f.delay_num.into(), 1, rate.into())?;
        frames.push(Frame {
            pixels,
            delay_ms_num: num,
            delay_ms_den: den,
        });
    }
    DecodedImage::finish(Format::Apng, frames, Some(anim.num_plays), orientation, o)
}
