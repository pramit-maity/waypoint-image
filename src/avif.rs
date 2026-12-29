//! AVIF item and sequence adapter. rav1d is built from Rust with external assembly disabled.
//! Its public API uses raw handles. Confine handle ownership and plane access here.
use crate::{
    DecodedImage, Format, Options, Result,
    hdr::Mapper,
    invalid,
    yuv::{Plane, Signal, View},
};
use heic_rs::Nclx;
use image::metadata::Orientation;
use rav1d::{
    include::dav1d::{
        data::Dav1dData,
        dav1d::{Dav1dContext, Dav1dSettings},
        headers::*,
        picture::Dav1dPicture,
    },
    src::lib::{
        dav1d_close, dav1d_data_create, dav1d_data_unref, dav1d_default_settings,
        dav1d_get_picture, dav1d_open, dav1d_picture_unref, dav1d_send_data,
    },
};
use std::{mem::MaybeUninit, ptr::NonNull};

#[derive(Default)]
pub(super) struct Session {
    ctx: Option<Dav1dContext>,
    packet: Dav1dData,
    picture: Dav1dPicture,
}
impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: A Session owns all three values. The API keeps the packet
        // initialized even on rejection. All handles are released exactly once.
        unsafe {
            if self.picture.r#ref.is_some() {
                dav1d_picture_unref(Some(NonNull::from(&mut self.picture)))
            }
            if self.packet.r#ref.is_some() {
                dav1d_data_unref(Some(NonNull::from(&mut self.packet)))
            }
            if self.ctx.is_some() {
                dav1d_close(Some(NonNull::from(&mut self.ctx)))
            }
        }
    }
}
impl Session {
    fn open(data: &[u8], o: Options) -> Result<Self> {
        if data.is_empty() {
            return Err(invalid("empty AV1 payload"));
        }
        let mut s = Self::default();
        let mut slot = MaybeUninit::<Dav1dSettings>::uninit();
        // SAFETY: default_settings initializes the entire settings struct.
        let mut settings = unsafe {
            dav1d_default_settings(NonNull::from(&mut slot).cast());
            slot.assume_init()
        };
        settings.n_threads = 1;
        settings.max_frame_delay = 1;
        settings.frame_size_limit = o.limits.max_pixels.clamp(1, u32::MAX as u64) as u32;
        // SAFETY: all output pointers refer to owned, initialized writable fields.
        // The settings live throughout open. The context stays live until Drop.
        unsafe {
            if dav1d_open(
                Some(NonNull::from(&mut s.ctx)),
                Some(NonNull::from(&mut settings)),
            )
            .0 != 0
            {
                return Err(invalid("AV1 setup failed"));
            }
        }
        s.feed(data, o)?;
        Ok(s)
    }
    fn feed(&mut self, data: &[u8], o: Options) -> Result<()> {
        if data.is_empty() {
            return Err(invalid("empty AV1 sample"));
        }
        // SAFETY: The exclusive borrow here excludes all plane views. Release
        // the last output but keep the decoder's own references for inter frames.
        unsafe {
            if self.picture.r#ref.is_some() {
                dav1d_picture_unref(Some(NonNull::from(&mut self.picture)))
            }
            if self.packet.r#ref.is_some() {
                dav1d_data_unref(Some(NonNull::from(&mut self.packet)))
            }
            let dst = dav1d_data_create(Some(NonNull::from(&mut self.packet)), data.len());
            if dst.is_null() {
                return Err(invalid("AV1 allocation failed"));
            }
            // data_create allocated exactly data.len() bytes in a fresh packet.
            std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());
            if dav1d_send_data(self.ctx, Some(NonNull::from(&mut self.packet))).0 != 0 {
                return Err(invalid("rejected AV1 bitstream"));
            }
            if dav1d_get_picture(self.ctx, Some(NonNull::from(&mut self.picture))).0 != 0 {
                return Err(invalid("missing AV1 picture"));
            }
        }
        let p = &self.picture.p;
        if p.w <= 0 || p.h <= 0 || !matches!(p.bpc, 8 | 10 | 12) {
            return Err(invalid("invalid AV1 dimensions or bit depth"));
        }
        o.limits.check(p.w as u32, p.h as u32, 1)?;
        Ok(())
    }
    fn header(&self) -> Result<&Dav1dSequenceHeader> {
        let h = self
            .picture
            .seq_hdr
            .ok_or_else(|| invalid("missing sequence header"))?;
        // SAFETY: the initialized picture owns this header for the borrow's lifetime.
        Ok(unsafe { h.as_ref() })
    }
    fn plane(&self, index: usize) -> Result<Plane<'_>> {
        let p = &self.picture;
        let (sx, sy) = match (index, p.p.layout) {
            (0, _) | (1 | 2, DAV1D_PIXEL_LAYOUT_I444) => (0, 0),
            (1 | 2, DAV1D_PIXEL_LAYOUT_I422) => (1, 0),
            (1 | 2, DAV1D_PIXEL_LAYOUT_I420) => (1, 1),
            _ => return Err(invalid("unsupported AV1 plane layout")),
        };
        let ptr = p.data[index].ok_or_else(|| invalid("missing AV1 plane"))?;
        let stride =
            usize::try_from(p.stride[index.min(1)]).map_err(|_| invalid("invalid AV1 stride"))?;
        let bytes = if p.p.bpc == 8 { 1 } else { 2 };
        let cols = (p.p.w as usize).div_ceil(1 << sx);
        let rows = (p.p.h as usize).div_ceil(1 << sy);
        if stride < cols * bytes
            || stride
                .checked_mul(rows)
                .is_none_or(|v| v > isize::MAX as usize)
        {
            return Err(invalid("short AV1 plane"));
        }
        let mut lines = Vec::with_capacity(rows);
        for y in 0..rows {
            // SAFETY: the default rav1d allocator provides a row of at least cols
            // samples for each of these rows. Derive dimensions from the output
            // layout, never the container. Borrow only active bytes, excluding padding.
            lines.push(unsafe {
                std::slice::from_raw_parts(ptr.cast::<u8>().as_ptr().add(y * stride), cols * bytes)
            });
        }
        Ok(Plane {
            lines,
            sx,
            sy,
            bytes,
        })
    }
}
fn check(meta: &avif_parse::AV1Metadata, o: Options) -> Result<()> {
    if !meta.still_picture {
        return Err(invalid("only AVIF still pictures are supported"));
    }
    o.limits
        .check(meta.max_frame_width.get(), meta.max_frame_height.get(), 1)
}

impl Session {
    pub(super) fn still(data: &[u8], o: Options) -> Result<Self> {
        check(
            &avif_parse::AV1Metadata::parse_av1_bitstream(data).map_err(invalid)?,
            o,
        )?;
        Self::open(data, o)
    }
    pub(super) fn view(&self, n: Option<Nclx>, alpha: bool) -> Result<View<'_>> {
        let hdr = self.header()?;
        let p = &self.picture.p;
        let signal = Signal {
            depth: p.bpc as u32,
            primaries: hdr.pri as u16,
            transfer: hdr.trc as u16,
            matrix: hdr.mtrx as u16,
            full: hdr.color_range != 0,
        }
        .container(n);
        let uv = if alpha || p.layout == DAV1D_PIXEL_LAYOUT_I400 {
            None
        } else {
            Some((self.plane(1)?, self.plane(2)?))
        };
        Ok(View {
            w: p.w as u32,
            h: p.h as u32,
            signal,
            y: self.plane(0)?,
            uv,
        })
    }
}
pub(crate) fn decode(bytes: &[u8], o: Options) -> Result<DecodedImage> {
    if bytes.get(8..12) == Some(b"avis") {
        sequence(bytes, o)
    } else {
        crate::heif::decode(bytes, o)
    }
}

fn sequence(bytes: &[u8], o: Options) -> Result<DecodedImage> {
    let movie = crate::sequence::movie(bytes, o)?;
    let mut color = Session::open(movie.color.samples[0], o)?;
    let mut alpha = movie
        .alpha
        .as_ref()
        .map(|a| Session::open(a.samples[0], o))
        .transpose()?;
    let mut frames = Vec::new();
    let mut mapping: Option<Mapper> = None;
    let dims = (color.picture.p.w as u32, color.picture.p.h as u32);
    o.limits.check(dims.0, dims.1, movie.color.samples.len())?;
    for (i, packet) in movie.color.samples.iter().enumerate() {
        if i > 0 {
            color.feed(packet, o)?;
            if let (Some(a), Some(track)) = (&mut alpha, &movie.alpha) {
                a.feed(track.samples[i], o)?;
            }
        }
        if (color.picture.p.w as u32, color.picture.p.h as u32) != dims {
            return Err(invalid("AVIF size changed"));
        }
        let (pixels, map) = crate::yuv::render(
            color.view(None, false)?,
            alpha.as_ref().map(|a| a.view(None, true)).transpose()?,
            movie.premul,
            o,
        )?;
        if i != 0 && mapping != map {
            return Err(invalid("inconsistent sequence color"));
        }
        mapping = map;
        let (num, den) = crate::delay(movie.color.durations[i], 1, movie.color.scale)?;
        frames.push(crate::Frame {
            pixels,
            delay_ms_num: num,
            delay_ms_den: den,
        })
    }
    let mut d = DecodedImage::finish(
        Format::Avif,
        frames,
        Some(movie.plays),
        Orientation::NoTransforms,
        o,
    )?;
    if let Some(m) = mapping {
        d.color_management = m.status();
        Ok(d)
    } else {
        crate::color::apply(d, crate::sequence::profile(bytes), bytes, o)
    }
}
