use browser_image::*;
use std::{fs, path::Path, time::Duration};
fn data(name: &str) -> Vec<u8> {
    fs::read(format!("tests/data/{name}")).unwrap()
}
fn reference(name: &str) -> Vec<u8> {
    fs::read(format!("tests/reference/{name}")).unwrap()
}
fn exe() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_imgdecode"))
}
fn compare(a: &[u8], b: &[u8], tolerance: u8) {
    assert_eq!(a.len(), b.len());
    for (i, (&x, &y)) in a.iter().zip(b).enumerate() {
        let permitted = if i % 4 == 3 { 0 } else { tolerance };
        assert!(
            x.abs_diff(y) <= permitted,
            "offset {i} was {x}, expected {y}"
        );
    }
}
fn codec(name: &str, fmt: Format, tolerance: u8) {
    let d = decode(&data(name)).unwrap();
    assert_eq!(d.format, fmt);
    let r = decode(&reference(&format!("{name}.png"))).unwrap();
    assert_eq!((d.width, d.height), (r.width, r.height));
    compare(d.frames[0].rgba(), r.frames[0].rgba(), tolerance)
}
#[test]
fn heic_rgba() {
    codec("alpha.heic", Format::Heic, 0)
}
#[test]
fn heic_grid() {
    codec("mosaic.heic", Format::Heic, 0)
}
#[test]
fn heic_grid_odd_boundaries() {
    codec("edges.heic", Format::Heic, 0)
}
#[test]
fn heic_lossy() {
    codec("portrait.heic", Format::Heic, 1)
}
#[test]
fn avif_alpha_grid() {
    codec("tiles.avif", Format::Avif, 0)
}
#[test]
fn avif_420_grid_seams() {
    codec("chroma.avif", Format::Avif, 2)
}
#[test]
fn avif_mirror() {
    let d = decode(&data("mirror.avif")).unwrap();
    let input = decode(&reference("opaque.png")).unwrap();
    assert_eq!(d.orientation, 2);
    for (x, y, p) in d.frames[0].pixels.enumerate_pixels() {
        assert_eq!(*p, input.frames[0].pixels[(191 - x, y)]);
    }
}
#[test]
fn crop_policy_and_rotation() {
    let bytes = data("crop.avif");
    let full = decode(&bytes).unwrap();
    let input = decode(&reference("opaque.png")).unwrap();
    assert_eq!((full.width, full.height, full.orientation), (128, 192, 8));
    for (x, y, p) in full.frames[0].pixels.enumerate_pixels() {
        assert_eq!(*p, input.frames[0].pixels[(191 - y, x)]);
    }
    let cropped = decode_with(
        &bytes,
        Options {
            all_avif_crops: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!((cropped.width, cropped.height), (109, 183));
    for (x, y, p) in cropped.frames[0].pixels.enumerate_pixels() {
        assert_eq!(*p, input.frames[0].pixels[(184 - y, 4 + x)]);
    }
    let raw = decode_with(
        &bytes,
        Options {
            apply_orientation: false,
            all_avif_crops: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        (raw.width, raw.height, raw.orientation_applied),
        (183, 109, false)
    );
}
#[test]
fn tiled_files_obey_limits() {
    for name in ["mosaic.heic", "tiles.avif", "pq-grid.avif", "edges.heic"] {
        let bytes = data(name);
        for limits in [
            Limits {
                max_pixels: 5000,
                ..Default::default()
            },
            Limits {
                max_side: 95,
                ..Default::default()
            },
            Limits {
                max_output: 16000,
                ..Default::default()
            },
        ] {
            assert!(
                matches!(
                    decode_with(
                        &bytes,
                        Options {
                            limits,
                            ..Default::default()
                        }
                    ),
                    Err(Error::Limit(_))
                ),
                "{name}"
            );
        }
        for n in [17, bytes.len() / 2, bytes.len() - 1] {
            assert!(decode(&bytes[..n]).is_err(), "{name} {n}");
        }
    }
}
#[test]
fn invalid_tile_count_and_reference() {
    let original = data("tiles.avif");
    let p = original.windows(4).position(|x| x == b"dimg").unwrap();
    for (pos, val) in [(p + 6, 5), (p + 8, 0xffff), (p + 8, 1)] {
        let mut b = original.clone();
        b[pos..pos + 2].copy_from_slice(&u16::to_be_bytes(val));
        assert!(decode(&b).is_err());
    }
}
#[test]
fn invalid_tile_dimensions() {
    let mut b = data("mosaic.heic");
    let p = b.windows(4).position(|x| x == b"ispe").unwrap();
    b[p + 8..p + 12].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(decode(&b).is_err());
}
#[test]
fn hdr_chromium_references() {
    for (name, expected) in [
        ("pq-grid.avif", ColorStatus::PqToSrgb),
        ("hlg.avif", ColorStatus::HlgToSrgb),
        ("pq.jxl", ColorStatus::PqToSrgb),
    ] {
        let d = decode(&data(name)).unwrap();
        assert_eq!(d.color_management, expected);
        compare(
            d.frames[0].rgba(),
            &reference(&format!("{name}.browser")),
            1,
        );
    }
}
#[test]
fn heic_pq_matches_hdr_ramp() {
    let d = decode(&data("pq.heic")).unwrap();
    assert_eq!(d.color_management, ColorStatus::PqToSrgb);
    let r = reference("pq-grid.avif.browser");
    compare(&d.frames[0].rgba()[..512], &r[..512], 4);
}
#[test]
fn mapping_controls() {
    let b = data("pq-grid.avif");
    let get = |tone_map, sdr_white_nits| {
        decode_with(
            &b,
            Options {
                tone_map,
                sdr_white_nits,
                ..Default::default()
            },
        )
        .unwrap()
    };
    let auto = get(ToneMap::Auto, 203);
    let off = get(ToneMap::Off, 203);
    let clip = get(ToneMap::Clip, 203);
    assert_eq!(off.color_management, ColorStatus::HdrUnmapped);
    let at = |d: &DecodedImage, x| d.frames[0].pixels[(x, 0)].0[0];
    assert!(at(&auto, 64) < at(&clip, 64));
    assert_eq!(at(&clip, 85), 255);
    assert!(at(&auto, 85) < 255);
    assert!(at(&off, 64).abs_diff(129) < 2);
    assert!(at(&get(ToneMap::Auto, 100), 64) > at(&auto, 64));
}
fn hdr_png(animation: bool, trc: u8, wide: bool) -> Vec<u8> {
    let mut b = vec![];
    let mut enc = png::Encoder::new(&mut b, 2, 1);
    enc.set_depth(if wide {
        png::BitDepth::Sixteen
    } else {
        png::BitDepth::Eight
    });
    enc.set_color(png::ColorType::Rgba);
    if animation {
        enc.set_animated(2, 3).unwrap();
    }
    let mut w = enc.write_header().unwrap();
    w.write_chunk(png::chunk::ChunkType(*b"cICP"), &[9, trc, 0, 1])
        .unwrap();
    let mut pixel = vec![128, 128, 128, 64, 255, 255, 255, 201];
    if wide {
        pixel = pixel.iter().flat_map(|&v| [v, v]).collect();
    }
    w.write_image_data(&pixel).unwrap();
    if animation {
        w.write_image_data(&pixel).unwrap();
    }
    w.finish().unwrap();
    b
}
#[test]
fn png_and_apng_cicp_preserve_alpha() {
    for animation in [false, true] {
        for wide in [false, true] {
            for (trc, status) in [(16, ColorStatus::PqToSrgb), (18, ColorStatus::HlgToSrgb)] {
                let d = decode(&hdr_png(animation, trc, wide)).unwrap();
                assert_eq!(d.frames.len(), 1 + usize::from(animation));
                assert_eq!(d.color_management, status);
                for f in d.frames {
                    assert_eq!(f.rgba()[3], 64);
                    assert_eq!(f.rgba()[7], 201);
                    assert!(f.rgba()[0].abs_diff(if trc == 16 { 132 } else { 100 }) <= 2);
                }
            }
        }
    }
}
#[test]
fn radiance_highlights() {
    let mut b = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 4\n".to_vec();
    for e in [128, 129, 130, 131] {
        b.extend_from_slice(&[128, 128, 128, e]);
    }
    let d = decode(&b).unwrap();
    assert_eq!(d.color_management, ColorStatus::LinearToSrgb);
    let ramp: Vec<_> = d.frames[0].pixels.pixels().map(|p| p.0[0]).collect();
    assert!(ramp.windows(2).all(|p| p[0] < p[1]), "{ramp:?}");
}
#[test]
fn worker_equivalence() {
    for name in [
        "pq.heic",
        "edges.heic",
        "alpha.heic",
        "pq-grid.avif",
        "hlg.avif",
        "pq.jxl",
        "tiles.avif",
        "crop.avif",
    ] {
        let bytes = data(name);
        let d =
            decode_isolated(exe(), &bytes, Options::default(), Duration::from_secs(20)).unwrap();
        let local = decode(&bytes).unwrap();
        assert_eq!(local.color_management, d.color_management);
        assert_eq!(local.frames[0].rgba(), d.frames[0].rgba());
    }
}
#[test]
fn progressive_jpeg_preview() {
    let b = data("progressive.jpg");
    let mut stream = ImageStream::new(Options::default());
    stream.push(&b[..b.len() * 2 / 3]).unwrap();
    let preview = stream
        .preview_isolated(exe(), Duration::from_secs(8))
        .unwrap();
    stream.push(&b[b.len() * 2 / 3..]).unwrap();
    let final_image = stream
        .finish_isolated(exe(), Duration::from_secs(8))
        .unwrap();
    assert_eq!(
        preview.frames[0].pixels.dimensions(),
        final_image.frames[0].pixels.dimensions()
    );
    assert_ne!(preview.frames[0].rgba(), final_image.frames[0].rgba());
    assert_eq!(
        final_image.frames[0].rgba(),
        decode(&b).unwrap().frames[0].rgba()
    );
}
#[test]
fn incremental_png_transparent_missing_rows() {
    let b = reference("portrait.heic.png");
    let mut s = ImageStream::new(Options::default());
    s.push(&b[..b.len() / 2]).unwrap();
    let d = s.preview().unwrap();
    let a = d.frames[0].rgba();
    assert!(a.as_chunks::<4>().0.iter().any(|p| p[3] == 255));
    assert_eq!(a.last(), Some(&0));
    assert!(s.finish().is_err());
}
#[test]
fn gif_preview_then_complete() {
    let b = data("move.gif");
    let mut s = ImageStream::new(Options::default());
    s.push(&b[..b.len() / 2]).unwrap();
    let d = s.preview().unwrap();
    assert_eq!(d.frames.len(), 1);
    s.push(&b[b.len() / 2..]).unwrap();
    let full = s.finish().unwrap();
    assert_eq!(full.frames.len(), 4);
    assert_eq!(d.frames[0].rgba(), full.frames[0].rgba());
}
#[test]
fn stream_overflow_is_terminal() {
    let mut opts = Options::default();
    opts.limits.max_input = 4;
    let mut s = ImageStream::new(opts);
    s.push(&[0; 4]).unwrap();
    assert_eq!(s.received(), 4);
    assert!(s.push(&[0]).is_err());
    assert!(s.finish().is_err());
}

fn svg_at(body: &str, time: u32) -> Result<DecodedImage> {
    let s =
        format!(r#"<svg width="100" height="60" xmlns="http://www.w3.org/2000/svg">{body}</svg>"#);
    decode_with(
        s.as_bytes(),
        Options {
            svg_time_ms: Some(time),
            ..Default::default()
        },
    )
}
#[test]
fn motion_uses_distance() {
    let d=svg_at(r#"<circle r="4" fill="red"><animateMotion path="M10 10 L30 10 L30 50" rotate="auto" dur="1s"/></circle>"#,500).unwrap();
    assert_eq!(d.frames[0].pixels[(30, 20)].0, [255, 0, 0, 255]);
}
#[test]
fn motion_on_a_local_bezier() {
    let d=svg_at(r##"<defs><path id="p" d="M10 10Q50 50 90 10"/></defs><circle r="3" fill="blue"><animateMotion dur="2s"><mpath href="#p"/></animateMotion></circle>"##,1000).unwrap();
    assert_eq!(d.frames[0].pixels[(50, 30)].0, [0, 0, 255, 255]);
}
#[test]
fn smil_timing_spline() {
    let d=svg_at(r#"<rect width="5" height="6" fill="red"><animate attributeName="x" dur="1s" from="0" to="80" calcMode="spline" keySplines="0.5 0 0.5 0"/></rect>"#,500).unwrap();
    assert_eq!(d.frames[0].pixels[(12, 2)].0, [255, 0, 0, 255]);
    assert_eq!(d.frames[0].pixels[(42, 2)].0, [0; 4]);
}
#[test]
fn local_target_and_timed_set() {
    let src = r##"<rect id="r" width="60" height="30" fill="blue"/><set href="#r" attributeName="fill" to="red" begin="50ms" dur="100ms"/>"##;
    for (time, color) in [
        (0, [0, 0, 255, 255]),
        (100, [255, 0, 0, 255]),
        (150, [0, 0, 255, 255]),
    ] {
        assert_eq!(svg_at(src, time).unwrap().frames[0].pixels[(1, 1)].0, color);
    }
}
#[test]
fn invalid_splines_and_external_motion_rejected() {
    for body in [
        r#"<rect><animate attributeName="x" from="1" to="50" dur="1s" calcMode="spline" keySplines="0 0 0 9"/></rect>"#,
        r#"<circle r="3"><animateMotion dur="2s"><mpath href="https://example.invalid/path.svg#p"/></animateMotion></circle>"#,
    ] {
        assert!(svg_at(body, 500).is_err());
    }
}
#[test]
fn display_p3_conversion() {
    let raw = decode(&reference("opaque.png")).unwrap();
    let d = decode(&data("p3.avif")).unwrap();
    assert_eq!(d.color_management, ColorStatus::WideGamutToSrgb);
    assert_ne!(d.frames[0].rgba(), raw.frames[0].rgba());
    let p = d.frames[0].pixels[(100, 30)].0;
    assert!(p[0] > raw.frames[0].pixels[(100, 30)].0[0]);
    assert_eq!(p[3], 255);
}
