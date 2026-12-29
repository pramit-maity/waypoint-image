use crate::hdr::Mapper;
use crate::{DecodedImage, Error, Format, Frame, Options, Result, invalid};
use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader,
    codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder},
    metadata::{LoopCount, Orientation},
};
use std::io::Cursor;

// Check the complete PNG envelope. Readers that stop after the pixel data may
// otherwise silently accept a truncated file. Never allocate based on a chunk length.
fn check_png(bytes: &[u8], o: Options) -> Result<Option<Mapper>> {
    let mut mapping = None;
    let mut seen_data = false;
    let mut tail = bytes.get(8..).ok_or_else(|| invalid("short PNG header"))?;
    while tail.len() >= 12 {
        let len = u32::from_be_bytes(tail[..4].try_into().unwrap()) as usize;
        if len > tail.len() - 12 {
            return Err(invalid("short PNG chunk"));
        }
        let crc = u32::from_be_bytes(tail[8 + len..12 + len].try_into().unwrap());
        if crc32fast::hash(&tail[4..8 + len]) != crc {
            return Err(invalid("PNG checksum mismatch"));
        }
        if &tail[4..8] == b"IDAT" {
            seen_data = true;
        }
        if &tail[4..8] == b"cICP" && !seen_data && len == 4 && tail[10..12] == [0, 1] {
            mapping = Mapper::new(tail[8].into(), tail[9].into(), o);
        }
        if &tail[4..8] == b"IEND" && len == 0 {
            return Ok(mapping);
        }
        tail = &tail[len + 12..];
    }
    Err(invalid("missing PNG end chunk"))
}

fn still(
    input: &[u8],
    mut d: impl ImageDecoder,
    format: Format,
    o: Options,
) -> Result<DecodedImage> {
    let (w, h) = d.dimensions();
    o.limits.check(w, h, 1)?;
    if d.total_bytes() > o.limits.codec().max_alloc.unwrap() {
        return Err(Error::Limit("codec working image"));
    }
    let orientation = d.orientation()?;
    if format == Format::Hdr {
        let m = Mapper::linear(o);
        let rgb = DynamicImage::from_decoder(d)?.into_rgb32f();
        let pixels = image::RgbaImage::from_fn(w, h, |x, y| {
            let [r, g, b] = m.convert(rgb[(x, y)].0);
            image::Rgba([r, g, b, 255])
        });
        let mut result = DecodedImage::still(format, pixels, orientation, o)?;
        result.color_management = m.status();
        return Ok(result);
    }
    let icc = d.icc_profile()?;
    let pixels = DynamicImage::from_decoder(d)?.into_rgba8();
    crate::color::apply(
        DecodedImage::still(format, pixels, orientation, o)?,
        icc.as_deref(),
        input,
        o,
    )
}

fn animation<'a>(
    d: impl AnimationDecoder<'a>,
    format: Format,
    dims: (u32, u32),
    orientation: Orientation,
    plays: Option<u32>,
    o: Options,
) -> Result<DecodedImage> {
    let plays = plays.unwrap_or_else(|| match d.loop_count() {
        LoopCount::Infinite => 0,
        LoopCount::Finite(n) => n.get(),
    });
    let mut frames = Vec::new();
    for next in d.into_frames() {
        o.limits.check(dims.0, dims.1, frames.len() + 1)?;
        let f = next?;
        if f.left() != 0 || f.top() != 0 || f.buffer().dimensions() != dims {
            return Err(invalid("expected composited frames"));
        }
        let (num, den) = f.delay().numer_denom_ms();
        frames.push(Frame {
            pixels: f.into_buffer(),
            delay_ms_num: num,
            delay_ms_den: den,
        });
        if o.first_only {
            break;
        }
    }
    DecodedImage::finish(format, frames, Some(plays), orientation, o)
}

pub(crate) fn decode(bytes: &[u8], kind: ImageFormat, o: Options) -> Result<DecodedImage> {
    let r = Cursor::new(bytes);
    let lim = o.limits.codec();
    let format = match kind {
        ImageFormat::Png => {
            let mapping = check_png(bytes, o)?;
            let mut d = PngDecoder::with_limits(r, lim)?;
            let dims = d.dimensions();
            o.limits.check(dims.0, dims.1, 1)?;
            if !d.is_apng()? {
                if let Some(m) = mapping {
                    let orientation = d.orientation()?;
                    let rgba = DynamicImage::from_decoder(d)?.into_rgba16();
                    let pixels =
                        image::RgbaImage::from_fn(dims.0, dims.1, |x, y| m.pixel16(rgba[(x, y)].0));
                    let mut out = DecodedImage::still(Format::Png, pixels, orientation, o)?;
                    out.color_management = m.status();
                    return Ok(out);
                }
                return still(bytes, d, Format::Png, o);
            }
            let orientation = d.orientation()?;
            let icc = d.icc_profile()?;
            let mut animation = if bytes.get(24) == Some(&16) {
                drop(d);
                crate::apng16::decode(bytes, orientation, o, mapping)?
            } else {
                animation(d.apng()?, Format::Apng, dims, orientation, None, o)?
            };
            if let Some(m) = mapping {
                if bytes.get(24) != Some(&16) {
                    for f in &mut animation.frames {
                        m.map8(&mut f.pixels);
                    }
                }
                animation.color_management = m.status();
                return Ok(animation);
            }
            return crate::color::apply(animation, icc.as_deref(), bytes, o);
        }
        ImageFormat::Gif => {
            // GIF's NETSCAPE count is *additional* repetitions. A missing
            // extension means one play. APNG/WebP already count the first play.
            let count = match gif::DecodeOptions::new()
                .read_info(bytes)
                .map_err(invalid)?
                .repeat()
            {
                gif::Repeat::Infinite => 0,
                gif::Repeat::Finite(n) => u32::from(n) + 1,
            };
            let mut d = GifDecoder::new(r)?;
            let dims = d.dimensions();
            o.limits.check(dims.0, dims.1, 1)?;
            d.set_limits(lim)?;
            let icc = d.icc_profile()?;
            return crate::color::apply(
                animation(
                    d,
                    Format::Gif,
                    dims,
                    Orientation::NoTransforms,
                    Some(count),
                    o,
                )?,
                icc.as_deref(),
                bytes,
                o,
            );
        }
        ImageFormat::WebP => {
            if bytes.len() < 12
                || u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize > bytes.len() - 8
            {
                return Err(invalid("short WebP container"));
            }
            let mut d = WebPDecoder::new(r)?;
            let dims = d.dimensions();
            o.limits.check(dims.0, dims.1, 1)?;
            d.set_limits(lim)?;
            if !d.has_animation() {
                return still(bytes, d, Format::WebP, o);
            }
            let orientation = d.orientation()?;
            let icc = d.icc_profile()?;
            return crate::color::apply(
                animation(d, Format::WebP, dims, orientation, None, o)?,
                icc.as_deref(),
                bytes,
                o,
            );
        }
        ImageFormat::Jpeg => Format::Jpeg,
        ImageFormat::Tiff => Format::Tiff,
        ImageFormat::Bmp => Format::Bmp,
        ImageFormat::Ico => Format::Ico,
        ImageFormat::Qoi => Format::Qoi,
        ImageFormat::Pnm => Format::Pnm,
        ImageFormat::Hdr => Format::Hdr,
        ImageFormat::Farbfeld => Format::Farbfeld,
        ImageFormat::Dds => Format::Dds,
        _ => return Err(Error::Unsupported),
    };
    let mut reader = ImageReader::with_format(r, kind);
    reader.limits(lim);
    still(bytes, reader.into_decoder()?, format, o)
}
