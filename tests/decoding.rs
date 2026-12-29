use browser_image::*;
fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("tests/data/{name}")).unwrap()
}
fn image(name: &str) -> DecodedImage {
    decode(&data(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}
fn check_pixels(name: &str, out: &DecodedImage, reference: &str, tolerance: u8) {
    let expected = data(reference);
    assert_eq!(out.info().decoded_bytes, expected.len() as u64, "{name}");
    for (i, (&a, b)) in out
        .frames
        .iter()
        .flat_map(|f| f.rgba())
        .zip(expected)
        .enumerate()
    {
        assert!(
            a.abs_diff(b) <= tolerance,
            "{name} byte {i} got {a} expected {b}±{tolerance}"
        )
    }
}
fn exact(name: &str, format: Format) {
    let d = image(name);
    assert_eq!(d.format, format);
    check_pixels(name, &d, &format!("{name}.ref"), 0);
}
#[test]
fn png_alpha() {
    exact("alpha.png", Format::Png);
    assert!(image("alpha.png").info().has_transparency)
}
#[test]
fn png_palette() {
    exact("palette.png", Format::Png)
}
#[test]
fn interlaced_png() {
    exact("adam7.png", Format::Png)
}
#[test]
fn png_16bit_gray() {
    let i = image("gray16.png");
    // Source samples are 0, 257, 32768, 65535. Normalize and round, never clip to 255.
    assert_eq!(
        i.frames[0].rgba(),
        [
            0, 0, 0, 255, 1, 1, 1, 255, 128, 128, 128, 255, 255, 255, 255, 255
        ]
    )
}
#[test]
fn progressive_jpeg() {
    exact("progressive.jpg", Format::Jpeg)
}
#[test]
fn cmyk_jpeg() {
    exact("cmyk.jpg", Format::Jpeg)
}
#[test]
fn exif_orientation() {
    for n in ["rotated.jpg", "rotated.png"] {
        let out = image(n);
        check_pixels(n, &out, &format!("{n}.ref"), 0);
        assert_eq!((out.width, out.height, out.orientation), (24, 32, 6));
        assert!(out.orientation_applied);
        let raw = decode_with(
            &data(n),
            Options {
                apply_orientation: false,
                ..Options::default()
            },
        )
        .unwrap();
        assert_eq!((raw.width, raw.height), (32, 24));
        assert!(!raw.orientation_applied)
    }
}
#[test]
fn webp_stills() {
    exact("static.webp", Format::WebP);
    exact("lossy.webp", Format::WebP)
}
#[test]
fn avif_alpha() {
    let out = image("alpha.avif");
    assert_eq!(out.format, Format::Avif);
    check_pixels("alpha.avif", &out, "alpha.avif.ref", 1);
    for (i, p) in out.frames[0].pixels.pixels().enumerate() {
        assert_eq!(p.0[3], (i % 4) as u8 * 85)
    }
}
#[test]
fn avif_420() {
    check_pixels("photo.avif", &image("photo.avif"), "photo.avif.ref", 2)
}
#[test]
fn avif_10_and_12_bit() {
    for n in ["still10.avif", "still12.avif"] {
        let out = image(n);
        assert_eq!((out.width, out.height), (31, 23));
        check_pixels(n, &out, &format!("{n}.ref"), 3);
    }
}
#[test]
fn lossless_jpeg_xl() {
    let out = image("rgb.jxl");
    assert_eq!(out.format, Format::Jxl);
    check_pixels("rgb.jxl", &out, "rgb.png.ref", 0)
}
#[test]
fn bmp_tiff_pnm_qoi() {
    for (n, f) in [
        ("classic.bmp", Format::Bmp),
        ("classic.tiff", Format::Tiff),
        ("pixels.ppm", Format::Pnm),
        ("rgb.qoi", Format::Qoi),
    ] {
        let out = image(n);
        assert_eq!(out.format, f);
        check_pixels(n, &out, "rgb.png.ref", 0)
    }
}
#[test]
fn farbfeld() {
    let i = image("four.ff");
    assert_eq!(i.format, Format::Farbfeld);
    assert!(i.frames[0].pixels.pixels().all(|p| p.0 == [255, 0, 0, 128]))
}
#[test]
fn ico_best_entry() {
    let i = image("icon.ico");
    assert_eq!((i.width, i.height, i.format), (24, 18, Format::Ico))
}
#[test]
fn hdr_dds() {
    for (n, f) in [("photo.hdr", Format::Hdr), ("photo.dds", Format::Dds)] {
        let i = image(n);
        assert_eq!((i.format, i.width, i.height), (f, 32, 24));
        assert_ne!(i.frames[0].pixels[(4, 4)], i.frames[0].pixels[(23, 20)])
    }
}
fn animation(n: &str, format: Format, plays: u32) {
    let out = image(n);
    assert_eq!(
        (out.format, out.plays, out.frames.len()),
        (format, Some(plays), 4)
    );
    check_pixels(n, &out, &format!("{n}.ref"), 0);
    assert_eq!(
        out.info().frame_delays_ms,
        [[30, 1], [90, 1], [130, 1], [180, 1]]
    );
    let preview = decode_with(
        &data(n),
        Options {
            first_only: true,
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(preview.frames.len(), 1);
    assert_eq!(preview.frames[0].rgba(), out.frames[0].rgba());
}
#[test]
fn gif_disposal_and_timing() {
    animation("move.gif", Format::Gif, 3)
}
#[test]
fn webp_disposal_and_timing() {
    animation("move.webp", Format::WebP, 2)
}
#[test]
fn apng_disposal_and_timing() {
    animation("move.png", Format::Apng, 2)
}
#[test]
fn gif_repeat_semantics() {
    for (n, plays) in [("once.gif", 1), ("endless.gif", 0)] {
        let out = image(n);
        assert_eq!(out.plays, Some(plays));
        check_pixels(n, &out, &format!("{n}.ref"), 0)
    }
}
#[test]
fn round_trip_png() {
    for n in [
        "alpha.png",
        "static.webp",
        "classic.bmp",
        "rgb.jxl",
        "move.gif",
        "photo.avif",
    ] {
        for frame in image(n).frames {
            let mut bytes = Vec::new();
            frame.write_png(&mut bytes).unwrap();
            assert_eq!(decode(&bytes).unwrap().frames[0].rgba(), frame.rgba())
        }
    }
}
#[test]
fn svg_straight_alpha_and_size() {
    let svg=br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="5"><rect width="5" height="5" fill="#ff0000" opacity="0.5"/></svg>"##;
    let out = decode_with(
        svg,
        Options {
            svg_width: Some(40),
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!((out.width, out.height, out.format), (40, 20, Format::Svg));
    let p = out.frames[0].pixels[(5, 5)];
    assert_eq!(&p.0[..3], &[255, 0, 0]);
    assert!(p.0[3].abs_diff(128) <= 1);
    assert_eq!(out.frames[0].pixels[(30, 4)].0, [0; 4]);
}
#[test]
fn svg_text() {
    let text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="270" height="70"><text x="5" y="45" font-size="29">Hello বাংলা नमस्ते</text></svg>"#;
    let out = decode(text.as_bytes()).unwrap();
    assert!(
        out.frames[0]
            .pixels
            .pixels()
            .filter(|p| p.0[3] > 64)
            .count()
            > 350
    )
}
#[test]
fn svg_external_content_disabled() {
    for el in [
        r#"<image href="x.png"/>"#,
        r#"<use href="https://example.invalid/x.svg"/>"#,
        "<foreignObject/>",
        "<script/>",
    ] {
        let svg =
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32">{el}</svg>"#);
        assert!(decode(svg.as_bytes()).is_err())
    }
    assert!(decode(b"<!DOCTYPE svg><svg/>").is_err());
}
#[test]
fn unsupported_and_empty_data() {
    for b in [
        b"" as &[u8],
        b"not an image",
        b"<html></html>",
        b"<svg",
        b"%PDF-1.4",
        b"GIF89a",
    ] {
        assert!(decode(b).is_err())
    }
}
#[test]
fn truncated_files() {
    for n in [
        "rgb.png",
        "move.webp",
        "move.gif",
        "progressive.jpg",
        "photo.avif",
        "classic.tiff",
        "rgb.jxl",
        "classic.bmp",
    ] {
        let d = data(n);
        for size in [1, 4, 8, 12] {
            assert!(decode(&d[..size]).is_err(), "{n} {size}")
        }
    }
    let p = data("rgb.png");
    assert!(decode(&p[..p.len() - 2]).is_err())
}
#[test]
fn png_crc() {
    let mut bytes = data("alpha.png");
    bytes[45] ^= 1;
    assert!(decode(&bytes).is_err())
}
#[test]
fn input_limit() {
    let opts = Options {
        limits: Limits {
            max_input: 24,
            ..Limits::default()
        },
        ..Options::default()
    };
    let mut input = std::io::Cursor::new(data("rgb.png"));
    assert!(matches!(
        decode_reader(&mut input, opts),
        Err(Error::Limit(_))
    ));
    assert_eq!(input.position(), 25)
}
#[test]
fn dimension_and_pixel_limits() {
    for lim in [
        Limits {
            max_side: 16,
            ..Limits::default()
        },
        Limits {
            max_pixels: 32,
            ..Limits::default()
        },
    ] {
        for n in [
            "rgb.png",
            "progressive.jpg",
            "move.gif",
            "move.webp",
            "rgb.jxl",
            "alpha.avif",
            "classic.bmp",
        ] {
            assert!(
                decode_with(
                    &data(n),
                    Options {
                        limits: lim,
                        ..Options::default()
                    }
                )
                .is_err(),
                "{n}"
            )
        }
    }
}
#[test]
fn animated_output_limits() {
    for limits in [
        Limits {
            max_frames: 2,
            ..Limits::default()
        },
        Limits {
            max_output: 24 * 16 * 4 * 3,
            ..Limits::default()
        },
    ] {
        for n in ["move.webp", "move.gif", "move.png"] {
            let opts = Options {
                limits,
                ..Options::default()
            };
            let d = data(n);
            assert!(decode_with(&d, opts).is_err(), "{n}");
            assert_eq!(
                decode_with(
                    &d,
                    Options {
                        first_only: true,
                        ..opts
                    }
                )
                .unwrap()
                .frames
                .len(),
                1
            )
        }
    }
}
#[test]
fn svg_invalid_width() {
    for width in [0, 17000] {
        assert!(
            decode_with(
                include_bytes!("../examples/lake.svg"),
                Options {
                    svg_width: Some(width),
                    ..Options::default()
                }
            )
            .is_err()
        )
    }
}
