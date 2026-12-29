use crate::{DecodedImage, Error, Format, Options, Result, invalid};
use image::{DynamicImage, RgbaImage, metadata::Orientation};
use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};
use serde::{Deserialize, Serialize};
use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ColorStatus {
    AssumedSrgb,
    PqToSrgb,
    HlgToSrgb,
    LinearToSrgb,
    HdrUnmapped,
    WideGamutToSrgb,
    IccToSrgb,
    JxlToSrgb,
    InvalidProfile,
    UnsupportedProfile,
}

// A profile is built once per image and reused for every animation frame.
// Alpha never participates in the transform.
pub(crate) fn apply(
    mut d: DecodedImage,
    profile: Option<&[u8]>,
    input: &[u8],
    o: Options,
) -> Result<DecodedImage> {
    let Some(blob) = profile else { return Ok(d) };
    if blob.len() > 8 << 20 {
        return Err(Error::Limit("ICC profile"));
    }
    let Ok(source) = ColorProfile::new_from_slice(blob) else {
        d.color_management = ColorStatus::InvalidProfile;
        return Ok(d);
    };
    let layout = match source.color_space {
        DataColorSpace::Rgb => Layout::Rgb,
        DataColorSpace::Gray => Layout::Gray,
        DataColorSpace::Cmyk if d.format == Format::Jpeg => Layout::Rgba,
        _ => {
            d.color_management = ColorStatus::UnsupportedProfile;
            return Ok(d);
        }
    };
    let target = ColorProfile::new_srgb();
    if layout == Layout::Gray {
        // Use a 16-bit transfer table even for 8-bit samples to avoid
        // quantizing dark tones before computing the output curve.
        let Ok(map) = source.create_transform_16bit(
            Layout::Gray,
            &target,
            Layout::Rgb,
            TransformOptions::default(),
        ) else {
            d.color_management = ColorStatus::UnsupportedProfile;
            return Ok(d);
        };
        let ramp: Vec<u16> = (0..=255u16).map(|x| x * 257).collect();
        let mut lut = [0u16; 768];
        map.transform(&ramp, &mut lut).map_err(invalid)?;
        for frame in &mut d.frames {
            for pixel in frame.pixels.pixels_mut() {
                let index = usize::from(pixel.0[0]) * 3;
                for c in 0..3 {
                    pixel.0[c] = ((u32::from(lut[index + c]) + 128) / 257) as u8
                }
            }
        }
        d.color_management = ColorStatus::IccToSrgb;
        return Ok(d);
    }
    let Ok(transform) =
        source.create_transform_8bit(layout, &target, Layout::Rgb, TransformOptions::default())
    else {
        d.color_management = ColorStatus::UnsupportedProfile;
        return Ok(d);
    };
    let width = d.width as usize;
    let mut out = vec![0u8; width * 3];
    let mut src = Vec::with_capacity(width * 4);
    let cmyk = if source.color_space == DataColorSpace::Cmyk {
        // The image crate has already converted its JPEG output to RGB. For a
        // CMYK ICC transform we need the original ink channels instead.
        let options = DecoderOptions::default()
            .set_max_width(o.limits.max_side as usize)
            .set_max_height(o.limits.max_side as usize)
            .jpeg_set_out_colorspace(ColorSpace::CMYK);
        let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(input), options);
        decoder.decode_headers().map_err(invalid)?;
        if !matches!(
            decoder.input_colorspace(),
            Some(ColorSpace::CMYK | ColorSpace::YCCK)
        ) {
            d.color_management = ColorStatus::UnsupportedProfile;
            return Ok(d);
        }
        let (w, h) = decoder
            .dimensions()
            .ok_or_else(|| invalid("JPEG dimensions"))?;
        o.limits.check(w as u32, h as u32, 1)?;
        let mut samples = decoder.decode().map_err(invalid)?;
        if samples.len() != w * h * 4 {
            return Err(invalid("CMYK sample count"));
        }
        for v in &mut samples {
            *v = 255 - *v
        }
        let rgba = RgbaImage::from_raw(w as u32, h as u32, samples)
            .ok_or_else(|| invalid("CMYK dimensions"))?;
        let mut oriented = DynamicImage::ImageRgba8(rgba);
        if d.orientation_applied {
            oriented.apply_orientation(
                Orientation::from_exif(d.orientation).ok_or_else(|| invalid("bad orientation"))?,
            )
        }
        let ink = oriented.into_rgba8();
        if ink.dimensions() != (d.width, d.height) {
            return Err(invalid("CMYK orientation mismatch"));
        }
        Some(ink)
    } else {
        None
    };
    for f in &mut d.frames {
        for (y, row) in f.pixels.as_mut().chunks_exact_mut(width * 4).enumerate() {
            src.clear();
            if let Some(ink) = &cmyk {
                src.extend_from_slice(&ink.as_raw()[y * width * 4..(y + 1) * width * 4])
            } else {
                for p in row.as_chunks::<4>().0 {
                    src.extend_from_slice(&p[..3])
                }
            }
            transform.transform(&src, &mut out).map_err(invalid)?;
            for (pixel, rgb) in row
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(out.as_chunks::<3>().0)
            {
                pixel[..3].copy_from_slice(rgb)
            }
        }
    }
    d.color_management = ColorStatus::IccToSrgb;
    Ok(d)
}
