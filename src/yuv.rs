//! Full-precision planar composition before chroma reconstruction and tone mapping.
use crate::{
    Options, Result, RgbaImage,
    hdr::{Mapper, byte},
    heif::Layout,
    invalid,
};
use heic_rs::{Nclx, Range};

pub(super) struct Plane<'a> {
    pub lines: Vec<&'a [u8]>,
    pub sx: u32,
    pub sy: u32,
    pub bytes: usize,
}
impl Plane<'_> {
    fn sample(&self, x: usize, y: usize) -> f32 {
        let (x0, y0) = (x >> self.sx, y >> self.sy);
        self.at(x0, y0)
    }
    fn at(&self, x: usize, y: usize) -> f32 {
        let row = self.lines[y];
        let i = x * self.bytes;
        if self.bytes == 1 {
            row[i] as f32
        } else {
            u16::from_ne_bytes([row[i], row[i + 1]]) as f32
        }
    }
    // Centered 4:2:0 and 4:2:2 chroma samples are half a luma pixel
    // from the nearest pair. Interpolate between neighbors at the edges too.
    fn chroma(&self, x: usize, y: usize) -> f32 {
        if self.sx == 0 {
            return self.at(x, y);
        }
        let neighbor = |v: usize, len: usize| {
            if v.is_multiple_of(2) {
                (v / 2).saturating_sub(1)
            } else {
                (v / 2 + 1).min(len - 1)
            }
        };
        let x1 = neighbor(x, self.lines[0].len() / self.bytes);
        let interpolate = |row| (3. * self.at(x / 2, row) + self.at(x1, row)) * 0.25;
        if self.sy == 0 {
            interpolate(y)
        } else {
            (3. * interpolate(y / 2) + interpolate(neighbor(y, self.lines.len()))) * 0.25
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Signal {
    pub depth: u32,
    pub primaries: u16,
    pub transfer: u16,
    pub matrix: u16,
    pub full: bool,
}
impl Signal {
    pub fn container(mut self, n: Option<Nclx>) -> Self {
        if let Some(n) = n {
            if n.primaries != 2 {
                self.primaries = n.primaries;
            }
            if n.transfer != 2 {
                self.transfer = n.transfer;
            }
            if n.matrix_code != 2 {
                self.matrix = n.matrix_code;
            }
            self.full = n.range == Range::Full;
        }
        self
    }
}
pub(super) struct View<'a> {
    pub w: u32,
    pub h: u32,
    pub signal: Signal,
    pub y: Plane<'a>,
    pub uv: Option<(Plane<'a>, Plane<'a>)>,
}

struct Buffer {
    data: Vec<u8>,
    stride: usize,
    sx: u32,
    sy: u32,
    bytes: usize,
}
impl Buffer {
    fn new(w: u32, h: u32, p: &Plane<'_>) -> Self {
        let stride = (w as usize).div_ceil(1 << p.sx) * p.bytes;
        let rows = (h as usize).div_ceil(1 << p.sy);
        Self {
            data: vec![0; stride * rows],
            stride,
            sx: p.sx,
            sy: p.sy,
            bytes: p.bytes,
        }
    }
    fn view(&self) -> Plane<'_> {
        Plane {
            lines: self.data.chunks_exact(self.stride).collect(),
            sx: self.sx,
            sy: self.sy,
            bytes: self.bytes,
        }
    }
    fn place(&mut self, x: u32, y: u32, p: &Plane<'_>) -> Result<()> {
        if (self.sx, self.sy, self.bytes) != (p.sx, p.sy, p.bytes)
            || !x.is_multiple_of(1 << p.sx)
            || !y.is_multiple_of(1 << p.sy)
        {
            return Err(invalid("misaligned or inconsistent chroma tiles"));
        }
        let start = ((x >> self.sx) as usize) * p.bytes;
        let top = (y >> self.sy) as usize;
        if start >= self.stride || top >= self.data.len() / self.stride {
            return Err(invalid("tile exceeds canvas"));
        }
        for (dst, src) in self
            .data
            .chunks_exact_mut(self.stride)
            .skip(top)
            .zip(&p.lines)
        {
            let n = src.len().min(dst.len() - start);
            dst[start..start + n].copy_from_slice(&src[..n]);
        }
        Ok(())
    }
}

pub(super) struct Canvas {
    w: u32,
    h: u32,
    signal: Signal,
    y: Buffer,
    uv: Option<(Buffer, Buffer)>,
}
impl Canvas {
    pub fn prefer_icc(&mut self) {
        if !matches!(self.signal.transfer, 16 | 18) {
            self.signal.primaries = 2;
        }
    }
    pub fn place(slot: &mut Option<Self>, l: &Layout, i: usize, v: View<'_>) -> Result<()> {
        if (v.w, v.h) != (l.tw, l.th) {
            return Err(invalid("tile raster disagrees with ispe"));
        }
        let c = slot.get_or_insert_with(|| Self {
            w: l.w,
            h: l.h,
            signal: v.signal,
            y: Buffer::new(l.w, l.h, &v.y),
            uv: v
                .uv
                .as_ref()
                .map(|(u, v)| (Buffer::new(l.w, l.h, u), Buffer::new(l.w, l.h, v))),
        });
        if v.signal != c.signal || v.uv.is_some() != c.uv.is_some() {
            return Err(invalid("inconsistent grid pixel format"));
        }
        let (x, y) = ((i as u32 % l.columns) * l.tw, (i as u32 / l.columns) * l.th);
        c.y.place(x, y, &v.y)?;
        if let (Some((u1, v1)), Some((u2, v2))) = (&mut c.uv, &v.uv) {
            u1.place(x, y, u2)?;
            v1.place(x, y, v2)?;
        }
        Ok(())
    }
    pub fn view(&self) -> View<'_> {
        View {
            w: self.w,
            h: self.h,
            signal: self.signal,
            y: self.y.view(),
            uv: self.uv.as_ref().map(|(u, v)| (u.view(), v.view())),
        }
    }
}

pub(super) fn render(
    color: View<'_>,
    alpha: Option<View<'_>>,
    premultiplied: bool,
    o: Options,
) -> Result<(RgbaImage, Option<Mapper>)> {
    let (w, h) = (color.w, color.h);
    if let Some(a) = &alpha
        && (a.w, a.h) != (w, h)
    {
        return Err(invalid("alpha dimensions differ"));
    }
    let alpha_max = alpha
        .as_ref()
        .map_or(255., |a| ((1u32 << a.signal.depth) - 1) as f32);
    let s = color.signal;
    let mapper = Mapper::new(s.primaries, s.transfer, o);
    let max = ((1u32 << s.depth) - 1) as f32;
    let shift = (1u32 << (s.depth - 8)) as f32;
    let (black, yrange, crange) = if s.full {
        (0., max, max)
    } else {
        (16. * shift, 219. * shift, 224. * shift)
    };
    let (kr, kb) = match s.matrix {
        1 => (0.2126, 0.0722),
        9 => (0.2627, 0.0593),
        4 => (0.30, 0.11),
        7 => (0.212, 0.087),
        0 | 2 | 5 | 6 => (0.299, 0.114),
        _ if color.uv.is_none() => (0.299, 0.114),
        _ => return Err(invalid("unsupported YUV matrix")),
    };
    let mut pixels = RgbaImage::new(w, h);
    for (x, y, pixel) in pixels.enumerate_pixels_mut() {
        let (x, y) = (x as usize, y as usize);
        let a = alpha.as_ref().map_or(1., |m| m.y.sample(x, y) / alpha_max);
        let l = (color.y.sample(x, y) - black) / yrange;
        let (r, g, b) = if let Some((u, v)) = &color.uv {
            let u = u.chroma(x, y);
            let v = v.chroma(x, y);
            if s.matrix == 0 {
                ((v - black) / yrange, l, (u - black) / yrange)
            } else {
                let r = l + 2. * (1. - kr) * (v - 128. * shift) / crange;
                let b = l + 2. * (1. - kb) * (u - 128. * shift) / crange;
                (r, (l - kr * r - kb * b) / (1. - kr - kb), b)
            }
        } else {
            (l, l, l)
        };
        let k = if premultiplied && a > 0. { 1. / a } else { 1. };
        let raw = [r * k, g * k, b * k];
        let [r, g, b] = match mapper {
            Some(m) => m.convert(raw),
            None => raw.map(byte),
        };
        pixel.0 = [r, g, b, byte(a)];
    }
    Ok((pixels, mapper))
}
