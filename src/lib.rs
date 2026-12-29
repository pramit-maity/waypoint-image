//! Independent image decoding for a browser. All frames are complete canvases
//! of straight-alpha RGBA8 pixels in row-major order, with no stride padding.
#![deny(unsafe_code)]
// Raw interfaces are confined to the AV1 and operating system adapters.
mod apng16;
mod apng_export;
#[allow(unsafe_code)]
mod avif;
mod color;
mod hdr;
mod heif;
mod yuv;
pub use color::ColorStatus;
pub use hdr::ToneMap;
mod jxl;
mod motion;
mod raster;
mod sequence;
mod smil;
mod stream;
mod svg;
pub use image::RgbaImage;
use image::{ImageEncoder, ImageFormat, metadata::Orientation};
use serde::{Deserialize, Serialize};
pub use stream::ImageStream;
#[allow(unsafe_code)]
pub mod worker;
use std::io::{Read, Write};
pub use worker::{Isolation, decode_isolated};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unrecognized or unsupported image format")]
    Unsupported,
    #[error("image limit exceeded ({0})")]
    Limit(&'static str),
    #[error("invalid image ({0})")]
    Invalid(String),
    #[error("{0}")]
    Codec(#[from] image::ImageError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}
pub type Result<T> = std::result::Result<T, Error>;
fn invalid(e: impl std::fmt::Display) -> Error {
    Error::Invalid(e.to_string())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Limits {
    pub max_input: u64,
    pub max_side: u32,
    pub max_pixels: u64,
    pub max_frames: usize,
    /// Total retained bytes across all decoded frames. Codec scratch space is separate.
    pub max_output: u64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input: 64 << 20,
            max_side: 16384,
            max_pixels: 32_000_000,
            max_frames: 256,
            max_output: 256 << 20,
        }
    }
}
impl Limits {
    fn check(self, w: u32, h: u32, count: usize) -> Result<()> {
        if w == 0 || h == 0 {
            return Err(invalid("zero dimension"));
        }
        if w > self.max_side || h > self.max_side {
            return Err(Error::Limit("width or height"));
        }
        let pixels = u64::from(w) * u64::from(h);
        if pixels > self.max_pixels {
            return Err(Error::Limit("pixel count"));
        }
        if count > self.max_frames {
            return Err(Error::Limit("frame count"));
        }
        if pixels
            .checked_mul(4)
            .and_then(|n| n.checked_mul(count as u64))
            .is_none_or(|n| n > self.max_output || n > isize::MAX as u64)
        {
            return Err(Error::Limit("decoded RGBA bytes"));
        }
        Ok(())
    }
    fn codec(self) -> image::Limits {
        let mut lim = image::Limits::default();
        lim.max_image_width = Some(self.max_side);
        lim.max_image_height = Some(self.max_side);
        lim.max_alloc = Some(self.max_output.saturating_mul(2).min(512 << 20));
        lim
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Options {
    pub limits: Limits,
    /// Decode a preview without processing subsequent animation frames.
    pub first_only: bool,
    pub apply_orientation: bool,
    /// Rasterize SVG at this width, preserving its aspect ratio.
    pub svg_width: Option<u32>,
    /// Render a single sampled SVG frame at this time.
    pub svg_time_ms: Option<u32>,
    /// Target frame rate for sampled SVG playback, from 1 to 120.
    pub svg_fps: u32,
    /// Optional single-play clip duration. Exact time snapshots take precedence.
    pub svg_duration_ms: Option<u32>,
    /// Select reduced-motion styles and return one frame.
    pub reduced_motion: bool,
    pub tone_map: ToneMap,
    /// Reference white for absolute HDR sources in cd/m². Clamped to 80–500.
    pub sdr_white_nits: u16,
    /// Honor AVIF clean apertures even when their origin is offset.
    pub all_avif_crops: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            first_only: false,
            apply_orientation: true,
            svg_width: None,
            svg_time_ms: None,
            svg_fps: 25,
            svg_duration_ms: None,
            reduced_motion: false,
            tone_map: ToneMap::Auto,
            sdr_white_nits: 203,
            all_avif_crops: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Png,
    Apng,
    Jpeg,
    Gif,
    WebP,
    Avif,
    Heic,
    Jxl,
    Svg,
    Bmp,
    Ico,
    Tiff,
    Qoi,
    Pnm,
    Hdr,
    Farbfeld,
    Dds,
}
impl Format {
    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Apng => "image/apng",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::WebP => "image/webp",
            Self::Avif => "image/avif",
            Self::Heic => "image/heic",
            Self::Jxl => "image/jxl",
            Self::Svg => "image/svg+xml",
            Self::Bmp => "image/bmp",
            Self::Ico => "image/x-icon",
            Self::Tiff => "image/tiff",
            Self::Qoi => "image/qoi",
            Self::Pnm => "image/x-portable-anymap",
            Self::Hdr => "image/vnd.radiance",
            Self::Farbfeld => "image/x-farbfeld",
            Self::Dds => "image/vnd-ms.dds",
        }
    }
}

#[derive(Debug)]
pub struct Frame {
    pub pixels: RgbaImage,
    /// The frame duration in milliseconds is the numerator divided by the denominator.
    pub delay_ms_num: u32,
    pub delay_ms_den: u32,
}
impl Frame {
    pub fn rgba(&self) -> &[u8] {
        self.pixels.as_raw()
    }
    pub fn write_png(&self, writer: impl Write) -> Result<()> {
        image::codecs::png::PngEncoder::new(writer).write_image(
            self.rgba(),
            self.pixels.width(),
            self.pixels.height(),
            image::ExtendedColorType::Rgba8,
        )?;
        Ok(())
    }
}
#[derive(Debug)]
pub struct DecodedImage {
    pub color_management: ColorStatus,
    pub isolation: Isolation,
    pub format: Format,
    pub width: u32,
    pub height: u32,
    /// Total animation plays, zero for forever, None for ordinary still images.
    pub plays: Option<u32>,
    pub frames: Vec<Frame>,
    /// The original orientation value, 1 for normal.
    pub orientation: u8,
    pub orientation_applied: bool,
    pub first_only: bool,
}
#[derive(Serialize, Debug)]
pub struct Info {
    pub color_management: ColorStatus,
    pub isolation: Isolation,
    pub format: Format,
    pub mime: &'static str,
    pub width: u32,
    pub height: u32,
    pub decoded_frames: usize,
    pub first_only: bool,
    pub plays: Option<u32>,
    pub original_orientation: u8,
    pub orientation_applied: bool,
    pub pixel_format: &'static str,
    pub bytes_per_row: u64,
    pub decoded_bytes: u64,
    pub has_transparency: bool,
    pub frame_delays_ms: Vec<[u32; 2]>,
}
impl DecodedImage {
    pub fn info(&self) -> Info {
        Info {
            color_management: self.color_management,
            isolation: self.isolation,
            format: self.format,
            mime: self.format.mime(),
            width: self.width,
            height: self.height,
            decoded_frames: self.frames.len(),
            first_only: self.first_only,
            plays: self.plays,
            original_orientation: self.orientation,
            orientation_applied: self.orientation_applied,
            pixel_format: "RGBA8 straight alpha",
            bytes_per_row: self.width as u64 * 4,
            decoded_bytes: self.frames.iter().map(|f| f.rgba().len() as u64).sum(),
            has_transparency: self
                .frames
                .iter()
                .any(|f| f.rgba().as_chunks::<4>().0.iter().any(|p| p[3] != 255)),
            frame_delays_ms: self
                .frames
                .iter()
                .map(|f| [f.delay_ms_num, f.delay_ms_den])
                .collect(),
        }
    }
    fn finish(
        format: Format,
        mut frames: Vec<Frame>,
        plays: Option<u32>,
        orientation: Orientation,
        opts: Options,
    ) -> Result<Self> {
        let first = frames.first().ok_or_else(|| invalid("no frames"))?;
        let dims = first.pixels.dimensions();
        opts.limits.check(dims.0, dims.1, frames.len())?;
        let orient = opts.apply_orientation && orientation != Orientation::NoTransforms;
        for f in &mut frames {
            if f.pixels.dimensions() != dims {
                return Err(invalid("inconsistent frame dimensions"));
            }
            if orient {
                let mut d = image::DynamicImage::ImageRgba8(std::mem::take(&mut f.pixels));
                d.apply_orientation(orientation);
                f.pixels = d.into_rgba8()
            }
        }
        let (width, height) = frames[0].pixels.dimensions();
        Ok(Self {
            isolation: Isolation::InProcess,
            color_management: if format == Format::Jxl {
                ColorStatus::JxlToSrgb
            } else {
                ColorStatus::AssumedSrgb
            },
            format,
            width,
            height,
            frames,
            plays,
            orientation: orientation.to_exif(),
            orientation_applied: orient,
            first_only: opts.first_only,
        })
    }
    fn still(
        format: Format,
        pixels: RgbaImage,
        orientation: Orientation,
        opts: Options,
    ) -> Result<Self> {
        Self::finish(
            format,
            vec![Frame {
                pixels,
                delay_ms_num: 0,
                delay_ms_den: 1,
            }],
            None,
            orientation,
            opts,
        )
    }
}

/// Read a bounded input, e.g. a file or a response body supplied by a loader.
pub fn decode_reader(reader: impl Read, opts: Options) -> Result<DecodedImage> {
    let mut bytes = Vec::new();
    reader
        .take(opts.limits.max_input.saturating_add(1))
        .read_to_end(&mut bytes)?;
    decode_with(&bytes, opts)
}
pub fn decode(bytes: &[u8]) -> Result<DecodedImage> {
    decode_with(bytes, Options::default())
}
/// Detect the format from the bytes. Filenames and external MIME labels are never needed.
pub fn decode_with(bytes: &[u8], opts: Options) -> Result<DecodedImage> {
    if bytes.len() as u64 > opts.limits.max_input {
        return Err(Error::Limit("encoded input bytes"));
    }
    if bytes.is_empty() {
        return Err(invalid("empty input"));
    }
    if bytes
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case(b"data:"))
    {
        // Bound the MIME parser independently from the size of the image.
        if !bytes.iter().take(4096).any(|&b| b == b',') {
            return Err(invalid("invalid or oversized data URL header"));
        }
        let url = data_url::DataUrl::process(std::str::from_utf8(bytes).map_err(invalid)?)
            .map_err(invalid)?;
        if url.mime_type().type_ != "image" {
            return Err(invalid("expected an image data URL"));
        }
        let (payload, _) = url.decode_to_vec().map_err(invalid)?;
        return decode_payload(&payload, opts);
    }
    decode_payload(bytes, opts)
}
fn decode_payload(bytes: &[u8], opts: Options) -> Result<DecodedImage> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        return svg::decode(bytes, opts);
    }
    if bytes.starts_with(b"\xff\x0a") || bytes.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n") {
        return jxl::decode(bytes, opts);
    }
    if bytes.get(4..8) == Some(b"ftyp") && bytes.len() >= 16 {
        let n = u32::from_be_bytes(bytes[..4].try_into().unwrap());
        let (start, end) = match n {
            0 => (8, bytes.len()),
            1 => (
                16,
                usize::try_from(u64::from_be_bytes(bytes[8..16].try_into().unwrap()))
                    .map_err(invalid)?,
            ),
            n => (8, n as usize),
        };
        let ftyp = bytes
            .get(start..end)
            .filter(|s| s.len() >= 8)
            .ok_or_else(|| invalid("invalid file type box"))?;
        let brands = ftyp.as_chunks::<4>().0;
        let has = |name: &[u8; 4]| &brands[0] == name || brands[2..].contains(name);
        if has(b"avif") || has(b"avis") {
            return avif::decode(bytes, opts);
        }
        if [
            b"heic", b"heix", b"heis", b"heim", b"hevc", b"hevx", b"mif1", b"msf1",
        ]
        .into_iter()
        .any(has)
        {
            return heif::decode(bytes, opts);
        }
    }
    if bytes
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(bytes)
        .trim_ascii_start()
        .starts_with(b"<")
    {
        return svg::decode(bytes, opts);
    }
    let fmt = image::guess_format(bytes).map_err(|_| Error::Unsupported)?;
    match fmt {
        ImageFormat::Avif => avif::decode(bytes, opts),
        other => raster::decode(bytes, other, opts),
    }
}

// Preserve fractional milliseconds without accumulating rounding error.
fn delay(ticks: u32, scale: u32, rate: u32) -> Result<(u32, u32)> {
    if rate == 0 || scale == 0 {
        return Err(invalid("zero animation time base"));
    }
    let n = u128::from(ticks) * u128::from(scale) * 1000;
    let d = u128::from(rate);
    let (mut a, mut b) = (n, d);
    while b != 0 {
        (a, b) = (b, a % b)
    }
    Ok((
        u32::try_from(n / a).map_err(|_| invalid("frame duration overflow"))?,
        (d / a) as u32,
    ))
}
