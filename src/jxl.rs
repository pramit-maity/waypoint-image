use crate::{DecodedImage, Format, Frame, Options, Result, RgbaImage, delay, invalid};
use image::metadata::Orientation;
use jxl_oxide::{AllocTracker, EnumColourEncoding, JxlImage, RenderingIntent};

pub(crate) fn decode(input: &[u8], opts: Options) -> Result<DecodedImage> {
    let max = opts.limits.codec().max_alloc.unwrap_or(512 << 20) as usize;
    let mut image = JxlImage::builder()
        .alloc_tracker(AllocTracker::with_limit(max))
        .read(input)
        .map_err(invalid)?;
    if !image.is_loading_done() {
        return Err(invalid("incomplete JPEG XL stream"));
    }
    let (w, h) = (image.width(), image.height());
    let n = image.num_loaded_keyframes();
    if n == 0 {
        return Err(invalid("no JPEG XL keyframes"));
    }
    let count = if opts.first_only { 1 } else { n };
    opts.limits.check(w, h, count)?;
    let timing = image
        .image_header()
        .metadata
        .animation
        .as_ref()
        .map(|a| (a.tps_numerator, a.tps_denominator, a.num_loops));
    let intent = RenderingIntent::Relative;
    let (enc, transfer) = match image.hdr_type() {
        Some(jxl_oxide::HdrType::Pq) => (EnumColourEncoding::bt2100_pq(intent), 16),
        Some(jxl_oxide::HdrType::Hlg) => (EnumColourEncoding::bt2100_hlg(intent), 18),
        _ => (EnumColourEncoding::srgb(intent), 13),
    };
    let mapping = if transfer == 13 {
        None
    } else {
        crate::hdr::Mapper::new(9, transfer, opts)
    };
    image.request_color_encoding(enc);
    let mut frames = Vec::with_capacity(count);
    for i in 0..count {
        let render = image.render_frame(i).map_err(invalid)?;
        let (num, den) = match timing {
            Some((tps, scale, _)) => delay(render.duration(), scale, tps)?,
            None => (0, 1),
        };
        let mut stream = render.stream();
        let channels = stream.channels() as usize;
        if (stream.width(), stream.height()) != (w, h) || !(1..=4).contains(&channels) {
            return Err(invalid("unexpected JPEG XL channel layout"));
        }
        let mut pixels = RgbaImage::new(w, h);
        if let Some(mapper) = mapping {
            let mut row = vec![0f32; w as usize * channels];
            for line in pixels.rows_mut() {
                if stream.write_to_buffer(&mut row) != row.len() {
                    return Err(invalid("short JPEG XL row"));
                }
                for (pixel, s) in line.zip(row.chunks_exact(channels)) {
                    let [r, g, b, a] = expand(s, 1.);
                    let [r, g, b] = mapper.convert([r, g, b]);
                    pixel.0 = [r, g, b, crate::hdr::byte(a)];
                }
            }
        } else {
            let mut row = vec![0u8; w as usize * channels];
            for line in pixels.rows_mut() {
                if stream.write_to_buffer(&mut row) != row.len() {
                    return Err(invalid("short JPEG XL row"));
                }
                for (pixel, s) in line.zip(row.chunks_exact(channels)) {
                    pixel.0 = expand(s, 255);
                }
            }
        }
        frames.push(Frame {
            pixels,
            delay_ms_num: num,
            delay_ms_den: den,
        });
    }
    let mut out = DecodedImage::finish(
        Format::Jxl,
        frames,
        timing.map(|a| a.2),
        Orientation::NoTransforms,
        opts,
    )?;
    if let Some(m) = mapping {
        out.color_management = m.status();
    }
    Ok(out)
}
fn expand<T: Copy>(s: &[T], opaque: T) -> [T; 4] {
    match *s {
        [v] => [v, v, v, opaque],
        [v, a] => [v, v, v, a],
        [r, g, b] => [r, g, b, opaque],
        [r, g, b, a] => [r, g, b, a],
        _ => unreachable!(),
    }
}
