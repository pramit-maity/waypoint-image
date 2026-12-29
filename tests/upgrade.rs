use base64::{Engine, engine::general_purpose::STANDARD};
use browser_image::*;
use std::{fs, io::Write, path::Path, process::Command, time::Duration};

fn file(name: &str) -> Vec<u8> {
    fs::read(format!("tests/data/{name}")).unwrap()
}
fn verify_animation(name: &str, kind: Format, plays: u32) {
    let bytes = file(name);
    let out = decode(&bytes).unwrap();
    assert_eq!((out.width, out.height, out.format), (24, 16, kind));
    assert_eq!(out.plays, Some(plays));
    assert_eq!(
        out.info().frame_delays_ms,
        [[30, 1], [90, 1], [130, 1], [180, 1]]
    );
    let pixels: Vec<_> = out
        .frames
        .iter()
        .flat_map(|f| f.rgba().iter().copied())
        .collect();
    assert_eq!(pixels, file(&format!("{name}.ref")));
    let first = decode_with(
        &bytes,
        Options {
            first_only: true,
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(first.frames.len(), 1);
    assert_eq!(first.frames[0].rgba(), out.frames[0].rgba());
}
#[test]
fn avif_with_alpha_track() {
    verify_animation("anim-alpha.avif", Format::Avif, 3)
}
#[test]
fn avif_infinite_loop() {
    verify_animation("anim-rgb.avif", Format::Avif, 0)
}
#[test]
fn jpeg_xl_transparency_and_timing() {
    verify_animation("move.jxl", Format::Jxl, 0)
}
#[test]
fn bounded_new_animations() {
    for name in ["move.jxl", "anim-alpha.avif", "anim-rgb.avif"] {
        let data = file(name);
        for limits in [
            Limits {
                max_frames: 1,
                ..Limits::default()
            },
            Limits {
                max_output: 6000,
                ..Limits::default()
            },
        ] {
            let o = Options {
                limits,
                ..Options::default()
            };
            assert!(decode_with(&data, o).is_err(), "{name}");
        }
    }
}
#[test]
fn truncated_animation() {
    for name in ["anim-alpha.avif", "move.jxl"] {
        let v = file(name);
        assert!(decode(&v[..v.len() / 2]).is_err())
    }
}
#[test]
fn bad_sample_count() {
    let mut v = file("anim-alpha.avif");
    let index = v.windows(4).position(|v| v == b"stsz").unwrap();
    v[index + 12..index + 16].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(decode(&v).is_err())
}
#[test]
fn bad_avif_offset() {
    let mut v = file("anim-rgb.avif");
    let index = v.windows(4).position(|v| v == b"stco").unwrap();
    v[index + 12..index + 16].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(decode(&v).is_err())
}

fn profile(name: &str, tolerance: u8) {
    let out = decode(&file(name)).unwrap();
    let expected = file(&format!("{name}.ref"));
    assert_eq!(out.color_management, ColorStatus::IccToSrgb);
    let pixels = out.frames[0].rgba();
    assert_eq!(pixels.len(), expected.len());
    let mut total = 0;
    for (i, (&a, b)) in pixels.iter().zip(expected).enumerate() {
        let diff = a.abs_diff(b);
        if i % 4 == 3 {
            assert_eq!(a, b, "alpha")
        }
        assert!(diff <= tolerance, "{name} sample {i} differs by {diff}");
        total += usize::from(diff)
    }
    assert!(total * 2 < pixels.len())
}
#[test]
fn embedded_rgb_png() {
    profile("a98.png", 1)
}
#[test]
fn embedded_rgb_jpeg() {
    profile("a98.jpg", 1)
}
#[test]
fn embedded_rgb_webp() {
    profile("a98.webp", 1)
}
#[test]
fn embedded_rgb_avif() {
    profile("a98.avif", 6)
}
#[test]
fn grayscale_icc() {
    profile("gray.png", 9)
}
#[test]
fn data_url() {
    let raw = file("alpha.png");
    let b64 = format!("data:image/png;base64,{}", STANDARD.encode(&raw));
    assert_eq!(
        decode(b64.as_bytes()).unwrap().frames[0].rgba(),
        file("alpha.png.ref")
    );
    assert!(decode(b"data:image/png;base64,@").is_err())
}
#[test]
fn svgz() {
    let original=br##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2"><path fill="#116699" d="M0 0h4v2H0z"/></svg>"##;
    let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(original).unwrap();
    let output = decode(&z.finish().unwrap()).unwrap();
    assert_eq!(
        (output.format, output.width, output.height),
        (Format::Svg, 4, 2)
    );
    assert_eq!(output.frames[0].pixels[(1, 1)].0, [17, 102, 153, 255])
}
#[test]
fn svg_embedded_png() {
    let data = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="24"><image width="32" height="24" href="data:image/png;base64,{}"/></svg>"#,
        STANDARD.encode(file("rgb.png"))
    );
    let d = decode(data.as_bytes()).unwrap();
    assert_eq!(d.frames[0].rgba(), file("rgb.png.ref"))
}
#[test]
fn svg_embedded_vector() {
    let vector=br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>"#;
    let data = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><image width="8" height="8" href="data:image/svg+xml;base64,{}"/></svg>"#,
        STANDARD.encode(vector)
    );
    let d = decode(data.as_bytes()).unwrap();
    assert_eq!(d.frames[0].pixels[(3, 3)].0, [255, 0, 0, 255])
}
#[test]
fn nested_script_blocked() {
    let s = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><script/></svg>"#;
    let data = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><image width="8" height="8" href="data:image/svg+xml;base64,{}"/></svg>"#,
        STANDARD.encode(s)
    );
    assert!(decode(data.as_bytes()).is_err())
}
const MOTION:&[u8]=br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="8"><rect x="0" width="6" height="8" fill="#0066cc"><animate attributeName="x" from="0" to="16" dur="200ms" repeatCount="3"/></rect></svg>"##;
#[test]
fn smil_frames() {
    let out = decode(MOTION).unwrap();
    assert_eq!(out.plays, Some(3));
    assert_eq!(out.frames.len(), 5);
    assert_eq!(out.info().frame_delays_ms, vec![[40, 1]; 5]);
    assert_eq!(out.frames[0].pixels[(2, 2)].0, [0, 102, 204, 255]);
    assert_eq!(out.frames[4].pixels[(2, 2)].0, [0; 4])
}
#[test]
fn smil_time_sample() {
    let out = decode_with(
        MOTION,
        Options {
            svg_time_ms: Some(300),
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(out.frames.len(), 1);
    assert_eq!(out.frames[0].pixels[(10, 3)].0, [0, 102, 204, 255])
}
#[test]
fn animated_transform_and_color() {
    let input = include_bytes!("../examples/orbit.svg");
    let snap = |ms| {
        decode_with(
            input,
            Options {
                svg_time_ms: Some(ms),
                ..Options::default()
            },
        )
        .unwrap()
    };
    let start = snap(0);
    let quarter = snap(500);
    assert_eq!(start.frames[0].pixels[(230, 90)].0, [230, 250, 255, 255]);
    assert_eq!(quarter.frames[0].pixels[(160, 160)].0, [180, 202, 249, 255]);
}
#[test]
fn smil_frame_budget() {
    assert!(
        decode_with(
            MOTION,
            Options {
                limits: Limits {
                    max_frames: 3,
                    ..Limits::default()
                },
                ..Options::default()
            }
        )
        .is_err()
    )
}
fn exe() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_imgdecode"))
}
#[test]
fn isolated_response_equivalence() {
    for name in [
        "rgb.png",
        "rotated.jpg",
        "a98.png",
        "anim-alpha.avif",
        "move.jxl",
        "move.webp",
    ] {
        let b = file(name);
        let inproc = decode(&b).unwrap();
        let out = decode_isolated(exe(), &b, Options::default(), Duration::from_secs(15)).unwrap();
        assert_ne!(out.isolation, Isolation::InProcess);
        #[cfg(target_os = "linux")]
        assert_eq!(out.isolation, Isolation::LinuxSeccomp);
        #[cfg(windows)]
        assert_eq!(out.isolation, Isolation::WindowsJobLowIntegrity);
        assert_eq!(out.format, inproc.format);
        assert_eq!(out.orientation, inproc.orientation);
        assert_eq!(out.color_management, inproc.color_management);
        assert_eq!(out.info().frame_delays_ms, inproc.info().frame_delays_ms);
        for (a, b) in out.frames.iter().zip(inproc.frames) {
            assert_eq!(a.rgba(), b.rgba())
        }
    }
}
#[test]
fn timeout_is_enforced() {
    let b = include_bytes!("../examples/lake.svg");
    assert!(matches!(
        decode_isolated(exe(), b, Options::default(), Duration::from_nanos(1)),
        Err(Error::Limit("worker timeout"))
    ))
}
#[test]
fn failure_does_not_poison_next_worker() {
    let decode = |b: &[u8]| decode_isolated(exe(), b, Options::default(), Duration::from_secs(8));
    assert!(decode(b"broken").is_err());
    assert!(decode(&file("rgb.png")).is_ok());
}
#[test]
fn worker_budget_restriction() {
    let o = Options {
        limits: Limits {
            max_frames: 257,
            ..Limits::default()
        },
        ..Options::default()
    };
    assert!(decode_isolated(exe(), &file("rgb.png"), o, Duration::from_secs(3)).is_err())
}
#[test]
fn svg_animation_cli() {
    let r = Command::new(exe())
        .args(["examples/orbit.svg", "--svg-time-ms", "500"])
        .output()
        .unwrap();
    assert!(r.status.success());
    let v: serde_json::Value = serde_json::from_slice(&r.stdout).unwrap();
    assert_eq!(v["decoded_frames"], 1);
    assert_eq!(v["format"], "svg")
}
#[test]
fn installed_self_test() {
    let r = Command::new(exe()).arg("--self-test").output().unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    assert!(String::from_utf8_lossy(&r.stdout).contains("All 9 checks passed"));
}
