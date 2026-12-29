use browser_image::*;
use png::{BlendOp, DisposeOp};

#[test]
fn percent_encoded_svg_url() {
    let bytes=b"DATA:image/svg+xml;charset=utf-8,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='2'%20height='1'%3E%3Crect%20width='2'%20height='1'%20fill='%2320abcf'/%3E%3C/svg%3E";
    let d = decode(bytes).unwrap();
    assert_eq!(d.format, Format::Svg);
    assert_eq!(d.frames[0].pixels[(1, 0)].0, [32, 171, 207, 255]);
}
#[test]
fn image_url_media_type_and_controls() {
    assert!(decode(b"data:text/html,%3Csvg%20xmlns='http://www.w3.org/2000/svg'/%3E").is_err());
    let url=b"data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='2'%20height='1'%3E%3Cscript/%3E%3C/svg%3E";
    assert!(decode(url).unwrap_err().to_string().contains("scripts"));
}
fn step(ms: u32, keys: &str) -> [u8; 4] {
    let input = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="#123"><animate attributeName="fill" values="#f00;#0f0;#00f" calcMode="discrete" {keys} dur="300ms" fill="freeze"/></rect></svg>"##
    );
    decode_with(
        input.as_bytes(),
        Options {
            svg_time_ms: Some(ms),
            ..Default::default()
        },
    )
    .unwrap()
    .frames[0]
        .pixels[(2, 2)]
        .0
}
#[test]
fn discrete_smil_displays_every_color() {
    assert_eq!(step(99, ""), [255, 0, 0, 255]);
    assert_eq!(step(100, ""), [0, 255, 0, 255]);
    assert_eq!(step(200, ""), [0, 0, 255, 255]);
    assert_eq!(step(300, ""), [0, 0, 255, 255]);
}
#[test]
fn discrete_key_times_may_end_before_one() {
    let keys = r#"keyTimes="0;0.2;0.5""#;
    assert_eq!(step(60, keys), [0, 255, 0, 255]);
    assert_eq!(step(150, keys), [0, 0, 255, 255]);
}
fn clip() -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, 2, 1);
    enc.set_depth(png::BitDepth::Sixteen);
    enc.set_color(png::ColorType::Rgba);
    enc.set_animated(4, 3).unwrap();
    enc.set_frame_delay(1, 60).unwrap();
    let mut writer = enc.write_header().unwrap();
    let red = [255, 255, 0, 0, 0, 0, 255, 255];
    let blue = [0, 0, 0, 0, 255, 255, 128, 0];
    writer.write_image_data(&red.repeat(2)).unwrap();
    writer.set_frame_dimension(1, 1).unwrap();
    writer.set_frame_position(1, 0).unwrap();
    writer.set_dispose_op(DisposeOp::Previous).unwrap();
    writer.set_blend_op(BlendOp::Over).unwrap();
    writer.write_image_data(&blue).unwrap();
    writer.set_dispose_op(DisposeOp::Background).unwrap();
    writer.write_image_data(&[0; 8]).unwrap();
    writer.set_dispose_op(DisposeOp::None).unwrap();
    writer.write_image_data(&blue).unwrap();
    writer.finish().unwrap();
    out
}
#[test]
fn apng16_blending_offsets_and_disposal() {
    let d = decode(&clip()).unwrap();
    assert_eq!(d.format, Format::Apng);
    assert_eq!(d.plays, Some(3));
    assert_eq!(d.info().frame_delays_ms, vec![[50, 3]; 4]);
    let red = [255, 0, 0, 255];
    for (frame, expected) in d
        .frames
        .iter()
        .zip([red, [127, 0, 128, 255], red, [0, 0, 255, 128]])
    {
        assert_eq!(frame.pixels[(0, 0)].0, red);
        assert_eq!(frame.pixels[(1, 0)].0, expected);
    }
}
#[test]
fn apng16_skip_default_poster() {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, 1, 1);
    enc.set_depth(png::BitDepth::Sixteen);
    enc.set_color(png::ColorType::GrayscaleAlpha);
    enc.set_animated(2, 0).unwrap();
    enc.set_sep_def_img(true).unwrap();
    let mut writer = enc.write_header().unwrap();
    writer.write_image_data(&[255; 4]).unwrap();
    writer.write_image_data(&[128, 0, 128, 0]).unwrap();
    writer.write_image_data(&[0, 0, 255, 255]).unwrap();
    writer.finish().unwrap();
    let d = decode(&out).unwrap();
    assert_eq!(d.frames.len(), 2);
    assert_eq!(d.frames[0].rgba(), [128, 128, 128, 128]);
    assert_eq!(d.frames[1].rgba(), [0, 0, 0, 255]);
}
#[test]
fn apng16_checks_frame_budget_before_decoding() {
    let mut opts = Options::default();
    opts.limits.max_frames = 1;
    let bytes = clip();
    assert!(matches!(decode_with(&bytes, opts), Err(Error::Limit(_))));
    opts.first_only = true;
    let d = decode_with(&bytes, opts).unwrap();
    assert_eq!(d.frames.len(), 1);
    assert_eq!(d.frames[0].rgba(), [255, 0, 0, 255, 255, 0, 0, 255]);
}
