use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};
fn app() -> Command {
    Command::new(env!("CARGO_BIN_EXE_imgdecode"))
}
struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("browser-image-{name}-{}", std::process::id()));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn demo_and_metadata() {
    let tmp = Scratch::new("demo");
    let p = tmp.0.join("preview.png");
    let out = app()
        .args(["--demo", "--svg-width", "320", "--json", "-", "--png"])
        .arg(&p)
        .output()
        .unwrap();
    assert!(out.status.success());
    let info: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(info["width"], 320);
    assert_eq!(info["height"], 180);
    assert_eq!(info["mime"], "image/svg+xml");
    let d = browser_image::decode(&fs::read(p).unwrap()).unwrap();
    assert_eq!((d.width, d.height), (320, 180))
}
#[test]
fn stdin_uses_bytes() {
    let mut child = app()
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(include_bytes!("data/alpha.png"))
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let info: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(info["format"], "png");
    assert_eq!(info["decoded_bytes"], 3072);
    assert_eq!(info["has_transparency"], true);
}
#[test]
fn animation_exports() {
    let tmp = Scratch::new("animation");
    let p = tmp.0.join("anim");
    let raw = tmp.0.join("third.rgba");
    let json = tmp.0.join("animation.json");
    let out = app()
        .args(["tests/data/move.webp", "--frame", "2", "--frames"])
        .arg(&p)
        .arg("--rgba")
        .arg(&raw)
        .arg("--json")
        .arg(&json)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(fs::read_dir(&p).unwrap().count(), 4);
    let data = browser_image::decode(&fs::read(p.join("frame-0002.png")).unwrap()).unwrap();
    let expected = include_bytes!("data/move.webp.ref");
    assert_eq!(&expected[3072..4608], data.frames[0].rgba());
    assert_eq!(fs::read(raw).unwrap(), data.frames[0].rgba());
    let info: serde_json::Value = serde_json::from_slice(&fs::read(json).unwrap()).unwrap();
    assert_eq!(info["decoded_frames"], 4);
    assert_eq!(info["frame_delays_ms"][2][0], 130)
}
#[test]
fn no_overwrite() {
    let tmp = Scratch::new("overwrite");
    let p = tmp.0.join("keep.png");
    fs::write(&p, b"keep me").unwrap();
    let run = app()
        .args(["tests/data/rgb.png", "--png"])
        .arg(&p)
        .output()
        .unwrap();
    assert!(!run.status.success());
    assert_eq!(fs::read(&p).unwrap(), b"keep me")
}
#[test]
fn bad_cli_inputs() {
    for args in [
        vec!["--demo", "--frame", "7"],
        vec!["--demo", "--max-pixels", "10"],
        vec!["--demo", "--max-mib", "0"],
        vec!["--demo", "--first", "--frame", "1"],
        vec!["--demo", "tests/data/rgb.png"],
        vec!["--unknown"],
        vec!["tests/data/move.gif", "--max-frames", "2"],
        vec!["--demo", "--svg-width", "0"],
    ] {
        let result = app().args(args).output().unwrap();
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).starts_with("imgdecode:"))
    }
}

#[test]
fn svg_to_apng_is_playable_and_lossless() {
    let tmp = Scratch::new("svg-apng");
    let path = tmp.0.join("dance.png");
    let input = "tests/svg/css-alternate.svg";
    let r = app()
        .args([input, "--svg-fps", "60", "--apng"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let data = browser_image::decode(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(data.format, browser_image::Format::Apng);
    assert_eq!(data.plays, Some(0));
    assert_eq!(data.frames.len(), 120);
    for i in [0, 15, 30, 45, 60, 75, 90, 105] {
        let snap = browser_image::decode_with(
            &fs::read(input).unwrap(),
            browser_image::Options {
                svg_time_ms: Some(i * 1000 / 60),
                ..Default::default()
            },
        )
        .unwrap();
        let f = &data.frames[i as usize];
        assert_eq!(f.delay_ms_num * 3, f.delay_ms_den * 50);
        assert!(f.rgba() == snap.frames[0].rgba())
    }
    assert!(
        !app()
            .args([input, "--apng"])
            .arg(path)
            .output()
            .unwrap()
            .status
            .success()
    )
}
#[test]
fn apng_rejects_static_input_before_creating_file() {
    let tmp = Scratch::new("no-apng");
    let path = tmp.0.join("still.png");
    let r = app()
        .args(["tests/svg/css-pivot.svg", "--first", "--apng"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(!r.status.success());
    assert!(!path.exists())
}
