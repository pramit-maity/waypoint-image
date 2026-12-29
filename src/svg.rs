use crate::{DecodedImage, Error, Format, Options, Result, RgbaImage, invalid};
use image::metadata::Orientation;
use resvg::{tiny_skia, usvg};
use std::{
    io::Read,
    sync::{Arc, Mutex},
};
use usvg::roxmltree;
const MAX_XML: usize = 8 << 20;
fn embedded(data: &[u8], o: Options, depth: u8, remaining: &Mutex<u64>) -> Result<usvg::ImageKind> {
    if depth >= 3 || data.len() > MAX_XML {
        return Err(Error::Limit("SVG image nesting or bytes"));
    }
    let mut opts = o;
    opts.first_only = true;
    opts.svg_time_ms = None;
    opts.svg_width = None;
    let available = *remaining.lock().map_err(invalid)?;
    opts.limits.max_pixels = opts.limits.max_pixels.min(available);
    if data.starts_with(b"data:") {
        return Err(invalid("nested data URL"));
    }
    let svg = data.starts_with(&[31, 139])
        || data
            .strip_prefix(b"\xef\xbb\xbf")
            .unwrap_or(data)
            .trim_ascii_start()
            .starts_with(b"<");
    let decoded = if svg {
        at_depth(data, opts, depth + 1)?
    } else {
        crate::decode_payload(data, opts)?
    };
    let mut budget = remaining.lock().map_err(invalid)?;
    *budget = budget
        .checked_sub(decoded.width as u64 * decoded.height as u64)
        .ok_or(Error::Limit("embedded image pixels"))?;
    let mut png = Vec::new();
    decoded.frames[0].write_png(&mut png)?;
    Ok(usvg::ImageKind::PNG(Arc::new(png)))
}

pub(crate) fn decode(bytes: &[u8], o: Options) -> Result<DecodedImage> {
    at_depth(bytes, o, 0)
}
fn at_depth(bytes: &[u8], o: Options, depth: u8) -> Result<DecodedImage> {
    let mut expanded = Vec::new();
    let bytes = if bytes.starts_with(&[31, 139]) {
        flate2::read::GzDecoder::new(bytes)
            .take((MAX_XML + 1) as u64)
            .read_to_end(&mut expanded)?;
        expanded.as_slice()
    } else {
        bytes
    };
    if bytes.len() > MAX_XML {
        return Err(Error::Limit("SVG input bytes"));
    }
    let text = std::str::from_utf8(bytes).map_err(invalid)?;
    // Legacy SVG exporters commonly put an inert W3C identifier in the prolog.
    // Discard that declaration only. Keep DTD parsing and entity loading off.
    let plain = without_legacy_declaration(text);
    let text = plain.as_ref();
    let xml = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 100_000,
            ..Default::default()
        },
    )
    .map_err(invalid)?;
    let root = xml.root_element();
    if root.tag_name().name() != "svg" {
        return Err(Error::Unsupported);
    }
    for n in xml.descendants().filter(|n| n.is_element()) {
        if matches!(n.tag_name().name(), "script" | "foreignObject") {
            return Err(invalid("scripts and foreign objects are disabled"));
        }
        for a in n.attributes().filter(|a| a.name() == "href") {
            let v = a.value().trim();
            let embedded =
                matches!(n.tag_name().name(), "image" | "feImage") && v.starts_with("data:image/");
            if !(v.starts_with('#') || embedded) {
                return Err(invalid("external SVG references disabled"));
            }
        }
    }
    let timeline = crate::smil::Timeline::parse(&xml, o)?;
    let fonts = usvg::FontdbResolver::new(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_font_data(include_bytes!("../fonts/NotoSans-Regular.ttf").to_vec());
        db.load_font_data(include_bytes!("../fonts/NotoSansBengali-Regular.ttf").to_vec());
        db.load_font_data(include_bytes!("../fonts/NotoSansDevanagari-Regular.ttf").to_vec());
        db.set_sans_serif_family("Noto Sans");
        db.set_serif_family("Noto Sans");
        db
    });
    let mut frames = Vec::new();
    let opt = usvg::Options {
        font_family: "Noto Sans".into(),
        max_depth: 128,
        ..Default::default()
    };
    for index in 0..timeline.count {
        let timestamp = o.svg_time_ms.map_or(
            index as f64 * timeline.ms as f64 / timeline.count as f64,
            |ms| ms as f64,
        );
        let snapshot = timeline.snapshot(text, timestamp)?;
        let doc = roxmltree::Document::parse_with_options(
            &snapshot,
            roxmltree::ParsingOptions {
                nodes_limit: 100_000,
                ..Default::default()
            },
        )
        .map_err(invalid)?;
        let failed = Mutex::new(None);
        let budget = Mutex::new(o.limits.max_pixels.min(16_000_000));
        let resolvers = usvg::Resolvers {
            font: &fonts,
            image_href: usvg::ImageHrefResolver {
                resolve_data: Box::new(|_, data, _, _| match embedded(&data, o, depth, &budget) {
                    Ok(img) => Some(img),
                    Err(e) => {
                        if let Ok(mut slot) = failed.lock() {
                            *slot = Some(e)
                        }
                        None
                    }
                }),
                resolve_string: Box::new(|_, _, _| None),
            },
        };
        let tree = usvg::Tree::from_xmltree(&doc, &opt, &resolvers).map_err(invalid)?;
        if let Some(err) = failed.lock().map_err(invalid)?.take() {
            return Err(err);
        }
        let size = tree.size();
        let w = o.svg_width.unwrap_or_else(|| size.width().ceil() as u32);
        let scale = w as f32 / size.width();
        let h = (size.height() * scale).round().max(1.) as u32;
        o.limits.check(w, h, timeline.count)?;
        if !scale.is_finite() {
            return Err(invalid("invalid SVG scale"));
        }
        let mut buf = tiny_skia::Pixmap::new(w, h).ok_or(Error::Limit("SVG allocation"))?;
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(scale, scale),
            &mut buf.as_mut(),
        );
        // tiny-skia stores premultiplied pixels. The browser interface is straight RGBA.
        let mut v = buf.take();
        for p in v.as_chunks_mut::<4>().0 {
            let a = p[3] as u32;
            if a > 0 && a < 255 {
                for c in &mut p[..3] {
                    *c = (((*c as u32 * 255 + a / 2) / a).min(255)) as u8
                }
            }
        }
        let image = RgbaImage::from_raw(w, h, v).ok_or_else(|| invalid("SVG buffer length"))?;
        let (num, den) = if timeline.plays.is_some() {
            crate::delay(timeline.ms, 1, timeline.count as u32 * 1000)?
        } else {
            (0, 1)
        };
        frames.push(crate::Frame {
            pixels: image,
            delay_ms_num: num,
            delay_ms_den: den,
        });
    }
    DecodedImage::finish(
        Format::Svg,
        frames,
        timeline.plays,
        Orientation::NoTransforms,
        o,
    )
}

fn without_legacy_declaration(input: &str) -> std::borrow::Cow<'_, str> {
    let mut rest = input.trim_start_matches('\u{feff}').trim_start();
    while rest.starts_with("<?xml ") || rest.starts_with("<!--") {
        let delim = if rest.starts_with("<!--") {
            "-->"
        } else {
            "?>"
        };
        let Some((_, tail)) = rest.split_once(delim) else {
            return input.into();
        };
        rest = tail.trim_start()
    }
    if !rest.starts_with("<!DOCTYPE") {
        return input.into();
    }
    let Some((decl, tail)) = rest.split_once('>') else {
        return input.into();
    };
    if decl.len() > 400 || decl[1..].contains(['[', ']', '<', '&']) {
        return input.into();
    }
    let normalized = decl
        .split_ascii_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('\'', "\"");
    if matches!(
        normalized.as_str(),
        r#"<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd""#
            | r#"<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.0//EN" "http://www.w3.org/TR/2001/REC-SVG-20010904/DTD/svg10.dtd""#
            | "<!DOCTYPE svg"
    ) {
        return format!("{}{}", &input[..input.len() - rest.len()], tail).into();
    }
    input.into()
}
