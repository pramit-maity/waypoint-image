//! Deterministic probes against visible pixels, timeline semantics and bounds.
use browser_image::{DecodedImage, Options, Result, RgbaImage, decode, decode_with};
use std::process::Command;
macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!("svg/", $name, ".svg"))
    };
}
fn snap(data: &[u8], ms: u32) -> RgbaImage {
    decode_with(
        data,
        Options {
            svg_time_ms: Some(ms),
            ..Default::default()
        },
    )
    .unwrap()
    .frames
    .remove(0)
    .pixels
}
fn src(body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="128" height="64">{body}</svg>"#)
}
fn rect(attrs: &str, animation: &str) -> String {
    src(&format!(
        r#"<rect width="16" height="16" {attrs}>{animation}</rect>"#
    ))
}
fn at(body: &str, ms: u32) -> RgbaImage {
    snap(src(body).as_bytes(), ms)
}
fn clip(data: &[u8], fps: u32, duration: Option<u32>) -> Result<DecodedImage> {
    decode_with(
        data,
        Options {
            svg_fps: fps,
            svg_duration_ms: duration,
            ..Default::default()
        },
    )
}
#[test]
fn multiple_css_animations_and_negative_delay() {
    let data = fixture!("css-alternate");
    assert_eq!(snap(data, 0)[(30, 15)].0, [255, 96, 0, 255]);
    assert_eq!(snap(data, 500)[(75, 15)].0, [48, 112, 255, 255]);
    assert_eq!(snap(data, 750)[(90, 20)][3], 255);
    assert_eq!(snap(data, 1250)[(90, 20)][3], 0);
    assert_eq!(snap(data, 1250)[(50, 20)][3], 255);
    assert_eq!(snap(data, 0), snap(data, 2000));
    assert_eq!(decode(data).unwrap().frames.len(), 50)
}
#[test]
fn stepped_timing_and_both_fill() {
    let d = fixture!("css-steps");
    for (ms, x) in [
        (0, 0),
        (499, 0),
        (500, 24),
        (750, 48),
        (1249, 72),
        (1250, 0),
        (2250, 96),
        (3000, 96),
    ] {
        assert_eq!(snap(d, ms)[(x + 1, 15)].0, [37, 139, 209, 255], "{ms}");
    }
}
#[test]
fn individual_transforms_share_a_pivot() {
    let d = fixture!("css-individual");
    assert_eq!(snap(d, 0)[(32, 14)][3], 0);
    assert_eq!(snap(d, 500)[(64, 14)][3], 255);
    assert_eq!(snap(d, 1000)[(118, 32)][3], 255)
}
#[test]
fn rotation_about_fill_box() {
    let d = fixture!("css-pivot");
    assert_eq!(snap(d, 0)[(79, 12)][3], 0);
    assert_eq!(snap(d, 500)[(79, 12)][3], 255);
    assert_eq!(snap(d, 0), snap(d, 2000))
}
#[test]
fn css_and_smil_follow_same_bezier() {
    for ms in [0, 107, 600, 1000, 1999] {
        let a = snap(fixture!("css-route"), ms);
        let b = snap(fixture!("smil-motion"), ms);
        assert!(a.pixels().filter(|p| p[3] > 200).count() > 48);
        assert_eq!(a.as_raw(), b.as_raw());
    }
}
#[test]
fn draw_normalized_path() {
    let n = |ms| {
        snap(fixture!("css-dash"), ms)
            .pixels()
            .filter(|p| p[3] > 128)
            .count()
    };
    assert_eq!(n(0), 0);
    assert!(n(250) < n(500) && n(500) < n(750));
    assert!(n(1000) > 850);
}
#[test]
fn css_linear_stops_overshoot_and_variables() {
    let d = fixture!("css-linear");
    assert_eq!(snap(d, 500)[(122, 20)][3], 255);
    assert_eq!(snap(d, 1000)[(122, 20)][3], 0);
    assert_eq!(snap(d, 750)[(80, 20)][3], 255)
}
#[test]
fn underlying_css_value_on_omitted_endpoints() {
    let d = fixture!("css-opacity");
    for (ms, a) in [(0, 230), (250, 128), (500, 26), (750, 128)] {
        assert!(snap(d, ms)[(45, 25)][3].abs_diff(a) <= 1)
    }
}
#[test]
fn reduced_motion_applies_author_styles_and_stops_playback() {
    let d = fixture!("css-reduced");
    let reduced = decode_with(
        d,
        Options {
            reduced_motion: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(reduced.plays, None);
    assert_eq!(reduced.frames.len(), 1);
    assert_eq!(reduced.frames[0].pixels[(10, 22)].0, [188, 66, 34, 255]);
    assert_eq!(snap(d, 500)[(10, 22)][3], 0)
}
#[test]
fn css_and_smil_morph_geometry() {
    let d = fixture!("css-path");
    assert_eq!(snap(d, 0)[(64, 20)][3], 255);
    assert_eq!(snap(d, 500)[(64, 20)][3], 0);
    assert_eq!(snap(d, 500)[(64, 40)][3], 255);
    assert_eq!(snap(d, 1000)[(64, 40)][3], 0);
    let d = fixture!("smil-path");
    assert_eq!(snap(d, 0)[(20, 20)][3], 255);
    assert_eq!(snap(d, 500)[(20, 20)][3], 0);
    let d = fixture!("smil-points");
    assert_eq!(snap(d, 0)[(18, 50)][3], 255);
    assert_eq!(snap(d, 1000)[(18, 50)][3], 0);
}
#[test]
fn smil_gradient_stops_interpolate() {
    let d = fixture!("smil-gradient");
    assert!(snap(d, 0)[(0, 32)][0] > 250);
    assert!(snap(d, 500)[(0, 32)][0].abs_diff(136) <= 2);
    assert!(snap(d, 1000)[(0, 32)][0] < 20);
}
#[test]
fn syncbase_offsets_and_freeze() {
    let d = fixture!("smil-sync");
    assert_eq!(snap(d, 500), snap(d, 750));
    assert_eq!(snap(d, 1000)[(110, 25)][3], 255);
    assert_eq!(snap(d, 1250)[(110, 45)][3], 255);
    let s = rect(
        "",
        r#"<animate attributeName="x" from="0" to="100" begin="first.end" dur="1s"/>
      <animate id="first" attributeName="y" from="0" to="20" dur="0.5s" fill="freeze"/>"#,
    );
    assert_eq!(snap(s.as_bytes(), 1000)[(52, 21)][3], 255)
}
#[test]
fn smil_additive_and_accumulated_transform() {
    let d = fixture!("smil-sum");
    for (ms, x) in [(0, 6), (500, 36), (750, 51), (1500, 96)] {
        assert_eq!(snap(d, ms)[(x + 1, 25)][3], 255);
        assert_eq!(snap(d, ms)[(x - 1, 25)][3], 0)
    }
}
#[test]
fn seek_fractional_iterations_and_cutoff() {
    let s = rect(
        "x=\"8\"",
        r#"<animate attributeName="x" by="80" dur="00:01" repeatCount="3" repeatDur="1.5s" fill="freeze"/>"#,
    );
    assert_eq!(snap(s.as_bytes(), 1600)[(50, 1)][3], 255);
    assert_eq!(decode(s.as_bytes()).unwrap().frames.len(), 38);
    let s = rect(
        "",
        r#"<animate attributeName="x" from="0" to="80" dur="1s" repeatCount="1.25" fill="freeze"/>"#,
    );
    assert_eq!(snap(s.as_bytes(), 1300)[(22, 1)][3], 255)
}
#[test]
fn smil_paced_uses_distances() {
    let s = rect(
        "",
        r#"<animate attributeName="x" values="0;10;100" dur="1s" calcMode="paced"/>"#,
    );
    assert_eq!(snap(s.as_bytes(), 500)[(51, 1)][3], 255);
}
#[test]
fn style_cascade_and_paused_reverse() {
    let s = src(r#"<style>
        @keyframes go { from {x:0px; fill:red} to {x:100px; fill:blue} }
        .a {animation:none}
        #b {animation:go 1s linear -250ms infinite reverse paused;fill:lime !important}
        </style><rect class="a" id="b" width="20" height="10"/>"#);
    let a = decode(s.as_bytes()).unwrap();
    assert_eq!(a.plays, None);
    assert_eq!(a.frames[0].pixels[(80, 1)].0, [0, 255, 0, 255]);
    assert_eq!(snap(s.as_bytes(), 0), snap(s.as_bytes(), 790))
}
#[test]
fn premultiplied_alpha_interpolation() {
    let s = rect(
        "",
        r#"<animate attributeName="fill" from="rgba(255,0,0,0)" to="blue" dur="1s"/>"#,
    );
    let p = snap(s.as_bytes(), 500)[(3, 3)].0;
    assert_eq!(&p[..3], &[0, 0, 255]);
    assert!(p[3].abs_diff(128) <= 1)
}
#[test]
fn mixed_loops_and_bounded_clip() {
    let s = rect(
        "",
        r#"<animate attributeName="x" from="0" to="100" dur="2s" repeatCount="indefinite"/>
        <animate attributeName="y" from="0" to="48" dur="3s" repeatCount="indefinite"/>"#,
    );
    let animation = decode(s.as_bytes()).unwrap();
    assert_eq!(animation.frames.len(), 150);
    assert_eq!(animation.plays, Some(0));
    assert_eq!(snap(s.as_bytes(), 0), snap(s.as_bytes(), 6000));
    assert_ne!(snap(s.as_bytes(), 0), snap(s.as_bytes(), 3000));
    assert!(clip(s.as_bytes(), 60, None).is_err());
    let c = clip(s.as_bytes(), 60, Some(1500)).unwrap();
    assert_eq!(c.frames.len(), 90);
    assert_eq!(c.plays, Some(1));
    assert_eq!(c.info().frame_delays_ms[0], [50, 3]);
    assert_eq!(c.frames[30].pixels, snap(s.as_bytes(), 500))
}
#[test]
fn frame_rates_and_limits() {
    let d = fixture!("css-pivot");
    assert_eq!(clip(d, 120, None).unwrap().frames.len(), 240);
    assert!(clip(d, 121, None).is_err());
    assert!(clip(d, 0, None).is_err());
    assert!(clip(d, 60, Some(0)).is_err());
    assert!(clip(d, 60, Some(u32::MAX)).is_err());
}
#[test]
fn inactive_interactive_or_cyclic_events_are_inert() {
    let sample = at(
        r#"<rect width="16" height="16">
    <animate attributeName="x" begin="click" from="0" to="50" dur="2s"/>
    <set id="a" begin="b.end" attributeName="fill" to="red"/>
    <set id="b" begin="a.end" attributeName="fill" to="red"/></rect>"#,
        1000,
    );
    assert_eq!(sample[(1, 1)].0, [0, 0, 0, 255])
}
#[test]
fn malformed_and_excessive_input_is_bounded() {
    for inner in [
        r#"<animate attributeName="onclick" values="0;1" dur="1s"/>"#,
        r#"<animate attributeName="x" dur="1s" values="0;NaN"/>"#,
        r#"<animate attributeName="points" dur="1s" values="0,1;1,2,3"/>"#,
        r#"<animate attributeName="d" dur="1s" from="M 0 0" to="bad"/>"#,
    ] {
        assert!(decode(rect("", inner).as_bytes()).is_err())
    }
    let many = r#"<animate attributeName="x" values="0;1" dur="1s"/>"#.repeat(257);
    assert!(decode(rect("", &many).as_bytes()).is_err());
    let data = src(
        r#"<style>@keyframes unsafe {to{fill:url(https://example.invalid);transform:rotate(1deg) &quot;}}</style><rect width="10" height="8" style="animation:unsafe 1s"/>"#,
    );
    assert_eq!(snap(data.as_bytes(), 500)[(4, 4)].0, [0, 0, 0, 255]);
}
#[test]
fn isolated_cli_honors_svg_options() {
    let exe = env!("CARGO_BIN_EXE_imgdecode");
    let run = |args: &[&str]| {
        Command::new(exe)
            .arg("tests/svg/css-alternate.svg")
            .args(args)
            .output()
            .unwrap()
    };
    for (args, n) in [
        (&["--svg-fps", "60", "--svg-duration-ms", "1000"][..], 60),
        (&["--reduced-motion"][..], 1),
    ] {
        let r = run(args);
        assert!(r.status.success());
        let v: serde_json::Value = serde_json::from_slice(&r.stdout).unwrap();
        assert_eq!(v["decoded_frames"], n);
    }
    assert!(!run(&["--svg-fps", "121"]).status.success());
}

#[test]
fn group_rotates_around_transformed_child() {
    let d = src(r#"<style>@keyframes spin {to{transform:rotate(180deg)}}
        #wheel {transform-origin:center;transform-box:fill-box;animation:spin 1s linear infinite}
        </style><g id="wheel"><g transform="translate(20 20)"><rect x="0" y="0" width="36" height="8"/></g></g>"#);
    let im = snap(d.as_bytes(), 500);
    assert_eq!(im[(38, 10)][3], 255);
    assert_eq!(im[(23, 23)][3], 0)
}
#[test]
fn mixed_demo_closes_at_four_seconds() {
    let d = include_bytes!("../examples/afterglow.svg");
    let a = snap(d, 0);
    let b = snap(d, 2000);
    assert_eq!(a.dimensions(), (640, 360));
    assert!(a.as_raw() != b.as_raw());
    assert!(a.as_raw() == snap(d, 4000).as_raw());
}
