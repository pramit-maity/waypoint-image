//! Bounded image response with on-demand, provisional previews.
//! Keep buffered bytes unchanged. Only a complete decode can authorize final display.
use crate::{
    DecodedImage, Error, Format, Options, Result, decode_isolated, decode_with, invalid, worker,
};
use image::metadata::Orientation;
use std::{io::Cursor, path::Path, time::Duration};
/// Accumulate a response in chunks. Request previews at the browser's paint rate.
/// A preview re-reads the available prefix, so avoid calling it for every packet.
pub struct ImageStream {
    bytes: Vec<u8>,
    opts: Options,
    failed: bool,
}
impl ImageStream {
    pub fn new(opts: Options) -> Self {
        Self {
            bytes: Vec::new(),
            opts,
            failed: false,
        }
    }
    pub fn push(&mut self, chunk: &[u8]) -> Result<()> {
        self.check()?;
        if chunk.len() as u64
            > self
                .opts
                .limits
                .max_input
                .saturating_sub(self.received() as u64)
        {
            self.failed = true;
            self.bytes.clear();
            return Err(Error::Limit("stream input"));
        }
        self.bytes
            .try_reserve(chunk.len())
            .map_err(|_| Error::Limit("stream allocation"))?;
        self.bytes.extend_from_slice(chunk);
        Ok(())
    }
    fn check(&self) -> Result<()> {
        if self.failed {
            Err(Error::Limit("stream input"))
        } else {
            Ok(())
        }
    }
    pub fn received(&self) -> usize {
        self.bytes.len()
    }
    /// Trusted local data only. A prefix may be too short to render yet.
    pub fn preview(&self) -> Result<DecodedImage> {
        self.check()?;
        preview(&self.bytes, self.opts)
    }
    /// For web images, the prefix and final body each run in a fresh worker.
    pub fn preview_isolated(&self, exe: &Path, timeout: Duration) -> Result<DecodedImage> {
        self.check()?;
        worker::run(
            exe,
            &self.bytes,
            Options {
                first_only: true,
                ..self.opts
            },
            timeout,
            true,
        )
    }
    pub fn finish(self) -> Result<DecodedImage> {
        self.check()?;
        decode_with(&self.bytes, self.opts)
    }
    pub fn finish_isolated(self, exe: &Path, timeout: Duration) -> Result<DecodedImage> {
        self.check()?;
        decode_isolated(exe, &self.bytes, self.opts, timeout)
    }
}
pub(crate) fn preview(input: &[u8], mut o: Options) -> Result<DecodedImage> {
    o.first_only = true;
    if input.starts_with(b"\x89PNG\r\n\x1a\n") {
        return png_rows(input, o);
    }
    if input.starts_with(b"\xff\xd8")
        && let Some(end) = last_scan(input)
    {
        let mut buf = input[..end].to_vec();
        buf.extend_from_slice(&[255, 217]);
        return decode_with(&buf, o);
    }
    // In particular GIF can return a complete frame before the trailer.
    decode_with(input, o)
}
// Return the byte after the last complete entropy-coded scan. Do not confuse
// lengths, embedded thumbnails, stuffing or restart markers with scan boundaries.
fn last_scan(data: &[u8]) -> Option<usize> {
    let mut pos = 2;
    let mut scan = false;
    let mut last = None;
    while pos + 1 < data.len() {
        if data[pos] != 255 {
            if !scan {
                break;
            }
            pos += 1;
            continue;
        }
        let marker = pos;
        while data.get(pos) == Some(&255) {
            pos += 1;
        }
        let Some(&tag) = data.get(pos) else {
            break;
        };
        pos += 1;
        if matches!(tag, 0 | 1 | 208..=215) {
            continue;
        }
        if scan {
            last = Some(marker);
            scan = false;
        }
        if tag == 217 || tag == 216 {
            break;
        }
        let Some(len) = data.get(pos..pos + 2) else {
            break;
        };
        let n = u16::from_be_bytes([len[0], len[1]]) as usize;
        if n < 2 || n > data.len() - pos {
            break;
        }
        pos += n;
        if tag == 218 {
            scan = true;
        }
    }
    last
}
fn png_rows(data: &[u8], o: Options) -> Result<DecodedImage> {
    let mut d = png::Decoder::new(Cursor::new(data));
    d.set_ignore_text_chunk(true);
    d.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = d.read_info().map_err(invalid)?;
    let (w, h) = r.info().size();
    o.limits.check(w, h, 1)?;
    if r.info().interlaced || r.info().animation_control.is_some() {
        return decode_with(data, o);
    }
    let mapping = r
        .info()
        .coding_independent_code_points
        .as_ref()
        .and_then(|c| {
            if c.matrix_coefficients == 0 && c.is_video_full_range_image {
                crate::hdr::Mapper::new(c.color_primaries.into(), c.transfer_function.into(), o)
            } else {
                None
            }
        });
    let orientation = r
        .info()
        .exif_metadata
        .as_deref()
        .and_then(Orientation::from_exif_chunk)
        .unwrap_or(Orientation::NoTransforms);
    let (kind, depth) = r.output_color_type();
    if depth != png::BitDepth::Eight {
        return Err(invalid("invalid preview bit depth"));
    }
    let mut pixels = crate::RgbaImage::new(w, h);
    let mut rows = 0;
    for line in pixels.rows_mut() {
        let row = match r.next_row() {
            Ok(Some(row)) => row,
            Ok(None) => break,
            Err(png::DecodingError::IoError(e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(e) => return Err(invalid(e)),
        };
        for (p, s) in line.zip(row.data().chunks_exact(kind.samples())) {
            p.0 = match *s {
                [v] => [v, v, v, 255],
                [v, a] => [v, v, v, a],
                [r, g, b] => [r, g, b, 255],
                [r, g, b, a] => [r, g, b, a],
                _ => return Err(invalid("unexpected PNG channels")),
            };
        }
        rows += 1;
    }
    if rows == 0 {
        return Err(invalid("no complete PNG row yet"));
    }
    let mut out = DecodedImage::still(Format::Png, pixels, orientation, o)?;
    if let Some(m) = mapping {
        m.map8(&mut out.frames[0].pixels);
        out.color_management = m.status();
        Ok(out)
    } else {
        crate::color::apply(out, r.info().icc_profile.as_deref(), data, o)
    }
}
