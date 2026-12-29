//! Shared HEIF item bounds, transforms, color and HEVC still decoding.
use crate::{DecodedImage, Error, Format, Options, Result, RgbaImage, invalid};
use heic_rs::{
    Mirror, Transform,
    meta::{
        Meta,
        iloc::Construction,
        iref::{RefKind, targets},
    },
    props,
};
use image::metadata::Orientation;

pub(crate) fn validate(meta: &Meta<'_>, len: usize) -> Result<()> {
    if meta.items.len() > 8192 || meta.refs.len() > 16384 || meta.locations.len() > 8192 {
        return Err(Error::Limit("HEIF item count"));
    }
    let mut total = 0u64;
    for l in &meta.locations {
        if l.construction == Construction::Item || l.extents.len() > 256 {
            return Err(invalid("unsupported HEIF extent construction"));
        }
        let length = match l.total_length() {
            Some(n) => n,
            None if l.extents.len() == 1 => len as u64,
            None => return Err(invalid("ambiguous HEIF extent length")),
        };
        total = total.saturating_add(length);
        if length > len as u64 || total > 4 * len as u64 {
            return Err(Error::Limit("HEIF extent bytes"));
        }
    }
    Ok(())
}

pub(crate) struct Layout {
    pub w: u32,
    pub h: u32,
    pub tw: u32,
    pub th: u32,
    pub columns: u32,
    pub ids: Vec<u32>,
}
/// Check the complete canvas and tile geometry before allocating any picture.
pub(crate) fn layout(
    meta: &Meta<'_>,
    file: &[u8],
    id: u32,
    o: Options,
    hevc: bool,
) -> Result<Layout> {
    let kind = meta
        .item(id)
        .ok_or_else(|| invalid("unknown picture item"))?;
    let props = props::gather(&meta.props, id).map_err(invalid)?;
    let (w, h, columns, rows, ids) = if kind.is_grid() {
        let payload = meta.item_data(file, id).map_err(invalid)?;
        if !matches!(payload.len(), 8 | 12)
            || payload[1] > 1
            || payload.len() != 8 + 4 * usize::from(payload[1])
        {
            return Err(invalid("invalid grid descriptor"));
        }
        let g = heic_rs::grid::parse(&payload).map_err(invalid)?;
        if g.tile_count() > 4096 {
            return Err(Error::Limit("HEIF tile count"));
        }
        let ids = targets(&meta.refs, id, RefKind::Dimg);
        heic_rs::grid::check_tiles(&g, ids).map_err(invalid)?;
        if props
            .ispe
            .is_some_and(|s| (s.width, s.height) != (g.output_width, g.output_height))
        {
            return Err(invalid("grid dimensions disagree"));
        }
        (
            g.output_width,
            g.output_height,
            g.columns,
            g.rows,
            ids.to_vec(),
        )
    } else {
        let s = props
            .ispe
            .ok_or_else(|| invalid("missing HEIF image dimensions"))?;
        (s.width, s.height, 1, 1, vec![id])
    };
    o.limits.check(w, h, 1)?;
    let mut size = None;
    let mut work = 0u64;
    let mut encoded = 0u64;
    for &tile in &ids {
        let info = meta
            .item(tile)
            .ok_or_else(|| invalid("missing HEIF tile"))?;
        if !(if hevc {
            info.is_hevc()
        } else {
            &info.item_type == b"av01"
        }) {
            return Err(invalid("unsupported HEIF picture or nested grid"));
        }
        let loc = meta
            .location(tile)
            .ok_or_else(|| invalid("missing tile location"))?;
        encoded = encoded.saturating_add(loc.total_length().unwrap_or(file.len() as u64));
        if encoded > o.limits.max_input.saturating_mul(2) {
            return Err(Error::Limit("HEIF tile payloads"));
        }
        let p = heic_rs::props::gather(&meta.props, tile).map_err(invalid)?;
        let s = p.ispe.ok_or_else(|| invalid("missing tile dimensions"))?;
        o.limits.check(s.width, s.height, 1)?;
        if let Some(prev) = size.replace((s.width, s.height))
            && prev != (s.width, s.height)
        {
            return Err(invalid("unequal tile sizes"));
        }
        let mut pixels = u64::from(s.width) * u64::from(s.height);
        if hevc {
            let hvcc = p
                .hvcc
                .ok_or_else(|| invalid("missing HEVC configuration"))?;
            let actual = heic_rs::hevc::probe(&hvcc.parameter_sets()).map_err(invalid)?;
            o.limits.check(actual.width, actual.height, 1)?;
            pixels = pixels.max(u64::from(actual.width) * u64::from(actual.height));
        }
        work = work.saturating_add(pixels);
        if work > o.limits.max_pixels.saturating_mul(4) {
            return Err(Error::Limit("HEIF coded tile pixels"));
        }
    }
    let (tw, th) = size.ok_or_else(|| invalid("empty grid"))?;
    if w.div_ceil(tw) != columns || h.div_ceil(th) != rows {
        return Err(invalid("tiles do not cover canvas"));
    }
    Ok(Layout {
        w,
        h,
        tw,
        th,
        columns,
        ids,
    })
}

pub(crate) fn finish(
    format: Format,
    pixels: RgbaImage,
    ts: &[Transform],
    o: Options,
) -> Result<DecodedImage> {
    if ts.len() > 8 {
        return Err(Error::Limit("HEIF transforms"));
    }
    let (width, height) = pixels.dimensions();
    let mut buf = heic_rs::Image {
        width,
        height,
        layout: heic_rs::PixelLayout::Rgba8,
        data: pixels.into_raw(),
    };
    let (mut turns, mut flip) = (0i32, false);
    for &t in ts {
        match t {
            Transform::Crop(c) => {
                if format == Format::Avif
                    && !o.all_avif_crops
                    && !matches!(
                        heic_rs::transform::crop_rect(buf.width, buf.height, c),
                        Ok((0, 0, _, _))
                    )
                {
                    continue;
                }
                buf = heic_rs::transform::crop(buf, c).map_err(invalid)?;
            }
            Transform::Rotate(r) => {
                turns += i32::from(r.degrees() / 90) * if flip { 1 } else { -1 };
                if o.apply_orientation {
                    buf = heic_rs::transform::rotate(buf, r);
                }
            }
            Transform::Mirror(m) => {
                // HEIF 2022 uses 0 for top/bottom and 1 for left/right.
                let m = match m {
                    Mirror::LeftRight => Mirror::TopBottom,
                    Mirror::TopBottom => Mirror::LeftRight,
                };
                if m == Mirror::TopBottom {
                    turns += 2;
                }
                flip = !flip;
                if o.apply_orientation {
                    buf = heic_rs::transform::mirror(buf, m);
                }
            }
        }
    }
    let exif = if flip { [2, 5, 4, 7] } else { [1, 6, 3, 8] }[turns.rem_euclid(4) as usize];
    let img = RgbaImage::from_raw(buf.width, buf.height, buf.data)
        .ok_or_else(|| invalid("invalid output size"))?;
    let mut d = DecodedImage::still(format, img, Orientation::NoTransforms, o)?;
    d.orientation = exif;
    d.orientation_applied = o.apply_orientation && exif != 1;
    Ok(d)
}

use crate::yuv::{Canvas, Plane, Signal, View};
use heic_rs::{ChromaFormat, Nclx, hevc};

fn native_plane(samples: &[u16], stride: u32, w: u32, h: u32, sx: u32, sy: u32) -> Plane<'_> {
    let lines = samples
        .chunks_exact(stride as usize)
        .take(h as usize)
        .map(|row| bytemuck::cast_slice(&row[..w as usize]))
        .collect();
    Plane {
        lines,
        sx,
        sy,
        bytes: 2,
    }
}
fn hevc_view<'a>(f: &'a hevc::Frame, n: Nclx, alpha: bool) -> Result<View<'a>> {
    f.validate().map_err(invalid)?;
    if !(8..=16).contains(&f.bit_depth) {
        return Err(invalid("HEVC bit depth"));
    }
    let (w, h) = (f.width, f.height);
    let y = native_plane(&f.y, f.y_stride, w, h, 0, 0);
    let uv = if alpha || f.chroma == ChromaFormat::Monochrome {
        None
    } else {
        let (cw, ch) = f.chroma.chroma_size(w, h);
        let plane = |data| {
            native_plane(
                data,
                f.c_stride,
                cw,
                ch,
                f.chroma.x_shift(),
                f.chroma.y_shift(),
            )
        };
        Some((plane(&f.cb), plane(&f.cr)))
    };
    let signal = Signal {
        depth: u32::from(f.bit_depth),
        primaries: n.primaries,
        transfer: n.transfer,
        matrix: n.matrix_code,
        full: n.range == heic_rs::Range::Full,
    };
    Ok(View {
        w,
        h,
        signal,
        y,
        uv,
    })
}

struct Picture<'a> {
    canvas: Canvas,
    profile: Option<&'a [u8]>,
}
fn picture<'a>(
    meta: &Meta<'a>,
    bytes: &[u8],
    id: u32,
    alpha: bool,
    o: Options,
    hevc: bool,
) -> Result<Picture<'a>> {
    let l = layout(meta, bytes, id, o, hevc)?;
    let mut canvas = None;
    let common = props::gather(&meta.props, id).map_err(invalid)?;
    let mut profile = common.icc;
    for (i, &t) in l.ids.iter().enumerate() {
        let item = props::gather(&meta.props, t).map_err(invalid)?;
        let data = meta.item_data(bytes, t).map_err(invalid)?;
        let n = common.nclx.or(item.nclx);
        profile = profile.or(item.icc);
        if hevc {
            let cfg = item
                .hvcc
                .ok_or_else(|| invalid("missing HEVC configuration"))?;
            let params = cfg.parameter_sets();
            let signal = hevc::video_signal(&params).map_err(invalid)?;
            let coded = cfg.split_nals(&data).map_err(invalid)?;
            let f = hevc::decode_still(&params, &coded).map_err(invalid)?;
            let view = hevc_view(&f, heic_rs::decode::pick_nclx(n, signal), alpha)?;
            Canvas::place(&mut canvas, &l, i, view)?;
        } else {
            let f = crate::avif::Session::still(&data, o)?;
            Canvas::place(&mut canvas, &l, i, f.view(n, alpha)?)?;
        }
    }
    Ok(Picture {
        canvas: canvas.ok_or_else(|| invalid("missing picture"))?,
        profile,
    })
}
pub(crate) fn decode(bytes: &[u8], o: Options) -> Result<DecodedImage> {
    let meta = heic_rs::meta::parse(bytes).map_err(invalid)?;
    validate(&meta, bytes.len())?;
    let id = meta.primary;
    let first = if meta.primary_item().map_err(invalid)?.is_grid() {
        let t = targets(&meta.refs, id, RefKind::Dimg)
            .first()
            .ok_or_else(|| invalid("missing tiles"))?;
        meta.item(*t).ok_or_else(|| invalid("missing first tile"))?
    } else {
        meta.primary_item().map_err(invalid)?
    };
    let hevc = first.is_hevc();
    let format = if hevc {
        Format::Heic
    } else if &first.item_type == b"av01" {
        Format::Avif
    } else {
        return Err(Error::Unsupported);
    };
    let props = props::gather(&meta.props, id).map_err(invalid)?;
    let mut alpha_id = None;
    for r in meta
        .refs
        .iter()
        .filter(|r| r.kind == RefKind::Auxl && r.to.contains(&id))
    {
        let p = heic_rs::props::gather(&meta.props, r.from).map_err(invalid)?;
        if p.auxc
            .is_some_and(|a| a.kind == heic_rs::props::simple::AuxKind::Alpha)
            && alpha_id.replace(r.from).is_some()
        {
            return Err(invalid("multiple alpha pictures"));
        }
    }
    let premul =
        alpha_id.is_some_and(|a| targets(&meta.refs, id, RefKind::Other(*b"prem")).contains(&a));
    let mut main = picture(&meta, bytes, id, false, o, hevc)?;
    let profile = main.profile;
    if profile.is_some() {
        main.canvas.prefer_icc();
    }
    let mask = alpha_id
        .map(|a| picture(&meta, bytes, a, true, o, hevc))
        .transpose()?;
    let (pixels, mapper) = crate::yuv::render(
        main.canvas.view(),
        mask.as_ref().map(|a| a.canvas.view()),
        premul,
        o,
    )?;
    drop((main, mask));
    let mut d = finish(format, pixels, &props.transforms, o)?;
    if let Some(m) = mapper {
        d.color_management = m.status();
        Ok(d)
    } else {
        crate::color::apply(d, profile, bytes, o)
    }
}
